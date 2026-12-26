//! Test and diagnostic client for the pikko_* protocols (Linux only).
//!
//!   probe toplevels          one JSON line per window update, until killed
//!   probe activity           {"last":{"time_ms":N,"now_ms":N}} once, then one
//!                            {"hardware_input":{"kind":K,"time_ms":N}} line
//!                            per hardware input event, until killed
//!   probe last               the `last` line only, then exit
//!   probe vptr-move X Y [W H]  a virtual pointer moves once to X,Y (absolute,
//!                            in a W x H extent, default 1440x900), then exits
//!   probe vptr-hold [clean MS]  a virtual pointer presses button 272 (left),
//!                            prints `held` and sleeps; with `clean MS` it
//!                            destroys the pointer after MS ms instead of
//!                            sleeping, prints `destroyed` and exits
//!   probe vkbd-hold KEYCODE [clean MS]  the same with a virtual keyboard
//!                            holding the evdev key KEYCODE (30 is `a`)
//!   probe shell-action APP_ID ACTION  runs pikko_shell_control window action
//!                            ACTION (1..8) on the window with that app id,
//!                            prints `ok`, or `protocol_error code=N
//!                            interface=I` if the compositor refused it
//!   probe shell-action-stale APP_ID ACTION  the same with a handle whose
//!                            window has closed: prints `ready` once it holds
//!                            the handle, waits for the window to close, then
//!                            sends the action; `ok` means the compositor
//!                            ignored it and the connection is still alive
//!   probe shell-action-not-window APP_ID ACTION  the same, but the object sent
//!                            as the window is the zwlr_foreign_toplevel_manager_v1
//!                            (a live object that is not a window handle)
//!   probe globals            the interface name of every global, one per line
//!   probe sandbox-socket PATH  listens on PATH as a security-context socket
//!                            (an app's restricted socket), prints `ready`
//!                            and sleeps; used to look at what apps may bind
//!   probe pap-provider APP_ID [RING]  a plutos_agent_v1 provider: maps a
//!                            200x150 window with that app id, makes its
//!                            scene, says hello and hands over a ring that
//!                            holds one frame ("hello from APP_ID" after the
//!                            header). RING is `good` (default) or a broken
//!                            one: `unsealed`, `growable`, `shrinkable`,
//!                            `write-sealed`, `size-lie`, `odd-size`,
//!                            `pipe-wake`, `semaphore-wake` (an eventfd made
//!                            with EFD_SEMAPHORE), or `no-role` (a good ring on a
//!                            surface without the xdg_toplevel role). Prints
//!                            JSON lines ({"mapped":true}, {"observed":{...}})
//!                            or `protocol_error code=N interface=I`, and
//!                            reads commands from stdin: `seq N` (scene
//!                            commit), `surface-commit`, `seq-commit-seq A B`
//!                            (commit A, surface commit, commit B, in one
//!                            flush), `fullscreen on|off`, `unmap`, `remap`;
//!                            each is answered by a JSON line.
//!                            RING `reference` is the Rust reference
//!                            provider instead (core/pap-conformance's
//!                            README.md, "The target"): a window whose tree
//!                            the conformance app checks, which answers
//!                            press with done and a result_seq, refuses an
//!                            invoke past its deadline ("late") without
//!                            running it and every verb it doesn't know,
//!                            writes nothing while unobserved, and sends
//!                            typing as text deltas and its long value in
//!                            snapshot parts. `broken` is the same with
//!                            seven rules broken on purpose: it runs late
//!                            invokes, says done to unknown verbs, puts the
//!                            secure field's value in its snapshots,
//!                            resends every upsert's role, counts text
//!                            offsets in UTF-16 units, sends one diff
//!                            after a drop before its snapshot and gives
//!                            its item the first item's id again when
//!                            observed again
//!   probe pap-tree-provider APP_ID TITLE SAYS  a provider as an app's toolkit
//!                            is one: a window titled TITLE whose tree (its
//!                            root says it is SAYS) has a button keyed
//!                            `notes.new`, a field keyed `body`, a status
//!                            named `ready` and 40 rows. It writes a snapshot
//!                            when it is observed, then diffs; after a
//!                            dropped frame, a snapshot again. Stdin commands:
//!                            `scroll DY` (every node but the root moves up
//!                            DY points, down for a negative DY, as content
//!                            scrolls), `rename NAME` (the status), `rename-held NAME`
//!                            (the same without the surface commit that shows
//!                            it), `show` (that commit), `flood BYTES` (that
//!                            many bytes of diffs as fast as they go;
//!                            {"flooded":{"bytes":N,"dropped":D,
//!                            "snapshots":S}}), `names` ({"names":[...]}, its
//!                            tree now, in order), `mute` (presses are
//!                            printed, not done or answered). A press (action 1) renames
//!                            the status `pressed N` and is answered done;
//!                            prints {"pressed":{"node":ID,"request":ID}}
//!   probe pap-flood N [hold]  makes N toplevel surfaces, each with a scene
//!                            and the same ring (one memfd and eventfd for
//!                            all, as a hostile app would); prints
//!                            {"rings":N}, or `protocol_error ...` then
//!                            {"accepted":K}; with `hold` it then sleeps
//!   probe pap-consumer       a plutos_agent_v1 consumer: one JSON line per
//!                            event (scene_added opens the ring with
//!                            pap-schema's RingConsumer and prints its first
//!                            frame), and stdin commands `features LIST`,
//!                            `subscribe`, `unsubscribe`, `resubscribe` (both
//!                            in one flush), `invoke HEX` (the
//!                            bytes to every scene it holds), `invoke-n N
//!                            HEX` (N of them at once), `invoke-sync-n N` (N
//!                            at once, each its own number as 4 bytes and
//!                            followed by a wl_display.sync, whose answer
//!                            prints {"synced":I}), `invoke-bytes N` (N
//!                            bytes of 0x5a), each answered by
//!                            {"done":"<command>"}; scene_rights and
//!                            invoke_refused are printed too
//!   probe pap-admin          a plutos_agent_v1 admin (the shell's side):
//!                            prints {"bound":true,"version":N}, then takes
//!                            stdin commands `set APP_ID RIGHTS FLAGS`,
//!                            `clear APP_ID`, `sites APP_ID LIST` (version
//!                            2: LIST is comma-separated origins, `-` for
//!                            none, sent in chunks of at most 3072 bytes)
//!                            and `sites-chunk APP_ID FLAGS TEXT` (one chunk
//!                            as it is: TEXT's commas become NULs, `-` is
//!                            empty, `big` is 3073 bytes), each answered by
//!                            {"done":"<command>"}; at version 3 (less with
//!                            PROBE_PAP_ADMIN_VERSION) it prints reading as
//!                            {"reading":{"apps":[...],"more":false}}
//!   probe pap-layer NAMESPACE [again|early-again]  a layer-shell surface in
//!                            that namespace with a scene (made after the
//!                            role; with early-again, before it) and a good
//!                            ring; prints {"mapped":true} or
//!                            `protocol_error ...`; with again or
//!                            early-again it then asks for a second scene on
//!                            the surface ({"again":"accepted"} or
//!                            `protocol_error ...`); then holds the surface
//!                            until killed
//!   probe pap-shell NAMESPACE  the shell's side (run as pikko-shell): a
//!                            layer surface in that namespace at the screen's
//!                            top left, with a scene and a good ring; prints
//!                            {"mapped":true}, then reads commands from stdin,
//!                            each answered by {"done":"<command>"}: `seq N`,
//!                            `surface-commit`, `move X Y` (its margins),
//!                            `size W H N` (a new size, seq N with the frame
//!                            that has it), `unmap`, `remap`, `unmap-rounds N`
//!                            (same scene), `rounds N` (a new surface, scene
//!                            and ring each time); and what the shell can get
//!                            wrong: `late-ring` (the role goes before
//!                            set_ring), `second-scene`, `bad-ring KIND`,
//!                            `ring-again`
//!   probe pap-popup APP_ID RRGGBB WxH  a window of that colour and size
//!                            (opaque, XRGB8888) with app id APP_ID; prints
//!                            {"mapped":true}, then reads commands from stdin,
//!                            each answered by {"done":"<command>"} once the
//!                            compositor has it: `popup X Y W H RRGGBB` (a
//!                            popup such as a tooltip, with no grab, its top
//!                            left at X,Y of the window), `popdown`, `window
//!                            APP_ID RRGGBB WxH` (a second window, mapped),
//!                            `unwindow` (it unmaps)
//!   probe pap-anim APP_ID WxH PERCENT  a plain window whose top PERCENT %
//!                            changes colour about 60 times a second (0: it
//!                            never changes); prints {"mapped":true}, then
//!                            runs until killed
//!   probe pap-anim APP_ID WxH PERCENT  a plain window of that size whose
//!                            top PERCENT % changes colour every frame (about
//!                            30 a second), the rest still; 0 never changes.
//!                            Prints {"mapped":true} and runs until stopped
//!                            (the canvas bench, PAP stage 6)
//!   probe pap-lock           locks the session (ext-session-lock) with one
//!                            lock surface that has a scene (made before the
//!                            role, its ring set after) and a good ring;
//!                            prints {"locked":true} or `protocol_error ...`,
//!                            then unlocks on the stdin command `unlock`
//!                            ({"unlocked":true})
//!
//! Connects to $WAYLAND_DISPLAY (an absolute path works), so on the trusted
//! socket it sees the pikko_* globals and the virtual-input managers.

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("Linux only");
}

#[cfg(target_os = "linux")]
fn main() {
    linux::run();
}

/// A binding of pikko_shell_control_manager_v1 whose window argument is the
/// wrong kind of object on purpose (see probe-not-a-window.xml).
#[cfg(target_os = "linux")]
#[allow(dead_code, non_camel_case_types, unused_imports, clippy::all)]
mod not_a_window {
    pub mod client {
        use wayland_client;
        use wayland_client::protocol::*;
        use wayland_protocols_wlr::foreign_toplevel::v1::client::*;

        pub mod __interfaces {
            use wayland_client::backend as wayland_backend;
            use wayland_protocols_wlr::foreign_toplevel::v1::client::__interfaces::*;
            wayland_scanner::generate_interfaces!("examples/probe-not-a-window.xml");
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!("examples/probe-not-a-window.xml");
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use pikko_wl_protocols::toplevel_info::client::pikko_toplevel_info_manager_v1::{
        self, PikkoToplevelInfoManagerV1,
    };
    use pikko_wl_protocols::toplevel_info::client::pikko_toplevel_info_v1::{
        self, PikkoToplevelInfoV1,
    };
    use pikko_wl_protocols::input_activity::client::pikko_input_activity_manager_v1::{
        self, PikkoInputActivityManagerV1,
    };
    use pikko_wl_protocols::input_activity::client::pikko_input_activity_v1::{
        self, PikkoInputActivityV1,
    };
    use pikko_wl_protocols::shell_control::client::pikko_shell_control_manager_v1::{
        self, PikkoShellControlManagerV1,
    };
    use std::collections::HashMap;
    use std::io::Write;
    use std::os::fd::AsFd;
    use std::time::{Duration, Instant};
    use wayland_client::backend::WaylandError;
    use wayland_client::DispatchError;
    use wayland_protocols::wp::security_context::v1::client::wp_security_context_manager_v1::{
        self, WpSecurityContextManagerV1,
    };
    use wayland_protocols::wp::security_context::v1::client::wp_security_context_v1::{
        self, WpSecurityContextV1,
    };
    use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
        self, ZwlrForeignToplevelHandleV1,
    };
    use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
        self, ZwlrForeignToplevelManagerV1,
    };
    use wayland_client::globals::GlobalListContents;
    use wayland_client::protocol::wl_pointer::ButtonState;
    use wayland_client::protocol::wl_seat::{self, WlSeat};
    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, event_created_child};
    use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_manager_v1::{
        self, ZwpVirtualKeyboardManagerV1,
    };
    use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::zwp_virtual_keyboard_v1::{
        self, ZwpVirtualKeyboardV1,
    };
    use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::{
        self, ZwlrVirtualPointerManagerV1,
    };
    use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::{
        self, ZwlrVirtualPointerV1,
    };

    #[derive(Default, Clone)]
    struct Win {
        id: u32,
        app_id: String,
        title: String,
        output: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        pid: u32,
        stacking: u32,
        state: u32,
        /// The window's accessibility object path (protocol version 2).
        a11y: Option<String>,
    }

    /// A wlr-foreign-toplevel window handle as the shell-action commands see it.
    struct Handle {
        proxy: ZwlrForeignToplevelHandleV1,
        app_id: String,
        closed: bool,
    }

    struct State {
        wins: HashMap<u32, Win>, // keyed by the protocol object's id
        handles: Vec<Handle>,
    }

    fn esc(s: &str) -> String {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    fn emit(line: &str) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<PikkoToplevelInfoManagerV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &PikkoToplevelInfoManagerV1,
            event: pikko_toplevel_info_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let pikko_toplevel_info_manager_v1::Event::Finished = event {
                emit("{\"finished\":true}");
            }
        }

        event_created_child!(State, PikkoToplevelInfoManagerV1, [
            pikko_toplevel_info_manager_v1::EVT_TOPLEVEL_OPCODE => (PikkoToplevelInfoV1, ()),
        ]);
    }

    impl Dispatch<PikkoToplevelInfoV1, ()> for State {
        fn event(
            state: &mut Self,
            obj: &PikkoToplevelInfoV1,
            event: pikko_toplevel_info_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use pikko_toplevel_info_v1::Event as E;
            use wayland_client::Proxy;
            let key = obj.id().protocol_id();
            let w = state.wins.entry(key).or_default();
            match event {
                E::Id { id } => w.id = id,
                E::AppId { app_id } => w.app_id = app_id,
                E::Title { title } => w.title = title,
                E::Geometry {
                    output,
                    x,
                    y,
                    width,
                    height,
                } => {
                    w.output = output;
                    w.x = x;
                    w.y = y;
                    w.width = width;
                    w.height = height;
                }
                E::Pid { pid } => w.pid = pid,
                E::Stacking { stacking } => w.stacking = stacking,
                E::State { state: s } => w.state = s,
                E::A11y { object_path, .. } => w.a11y = Some(object_path),
                E::Done => emit(&format!(
                    "{{\"id\":{},\"app_id\":{},\"title\":{},\"output\":{},\"x\":{},\"y\":{},\"width\":{},\"height\":{},\"pid\":{},\"stacking\":{},\"state\":{}{}}}",
                    w.id,
                    esc(&w.app_id),
                    esc(&w.title),
                    esc(&w.output),
                    w.x,
                    w.y,
                    w.width,
                    w.height,
                    w.pid,
                    w.stacking,
                    w.state,
                    w.a11y
                        .as_deref()
                        .map(|p| format!(",\"a11y_path\":{}", esc(p)))
                        .unwrap_or_default()
                )),
                E::Closed => {
                    emit(&format!("{{\"id\":{},\"closed\":true}}", w.id));
                    state.wins.remove(&key);
                    obj.destroy();
                }
                _ => {}
            }
        }
    }

    impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
        fn event(
            state: &mut Self,
            _: &ZwlrForeignToplevelManagerV1,
            event: zwlr_foreign_toplevel_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } = event {
                state.handles.push(Handle {
                    proxy: toplevel,
                    app_id: String::new(),
                    closed: false,
                });
            }
        }

        event_created_child!(State, ZwlrForeignToplevelManagerV1, [
            zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
        ]);
    }

    impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
        fn event(
            state: &mut Self,
            obj: &ZwlrForeignToplevelHandleV1,
            event: zwlr_foreign_toplevel_handle_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            use zwlr_foreign_toplevel_handle_v1::Event as E;
            let Some(h) = state.handles.iter_mut().find(|h| &h.proxy == obj) else {
                return;
            };
            match event {
                E::AppId { app_id } => h.app_id = app_id,
                E::Closed => h.closed = true,
                _ => {}
            }
        }
    }

    impl Dispatch<PikkoShellControlManagerV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &PikkoShellControlManagerV1,
            _: pikko_shell_control_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl
        Dispatch<
            crate::not_a_window::client::pikko_shell_control_manager_v1::PikkoShellControlManagerV1,
            (),
        > for State
    {
        fn event(
            _: &mut Self,
            _: &crate::not_a_window::client::pikko_shell_control_manager_v1::PikkoShellControlManagerV1,
            _: crate::not_a_window::client::pikko_shell_control_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<WpSecurityContextManagerV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &WpSecurityContextManagerV1,
            _: wp_security_context_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<WpSecurityContextV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &WpSecurityContextV1,
            _: wp_security_context_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    fn join_ms(hi: u32, lo: u32) -> u64 {
        (u64::from(hi) << 32) | u64::from(lo)
    }

    impl Dispatch<PikkoInputActivityManagerV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &PikkoInputActivityManagerV1,
            _: pikko_input_activity_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<PikkoInputActivityV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &PikkoInputActivityV1,
            event: pikko_input_activity_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                pikko_input_activity_v1::Event::Last {
                    time_hi,
                    time_lo,
                    now_hi,
                    now_lo,
                } => emit(&format!(
                    "{{\"last\":{{\"time_ms\":{},\"now_ms\":{}}}}}",
                    join_ms(time_hi, time_lo),
                    join_ms(now_hi, now_lo)
                )),
                pikko_input_activity_v1::Event::HardwareInput {
                    kind,
                    time_hi,
                    time_lo,
                } => emit(&format!(
                    "{{\"hardware_input\":{{\"kind\":{},\"time_ms\":{}}}}}",
                    kind,
                    join_ms(time_hi, time_lo)
                )),
                _ => {}
            }
        }
    }

    impl Dispatch<WlSeat, ()> for State {
        fn event(
            _: &mut Self,
            _: &WlSeat,
            _: wl_seat::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwlrVirtualPointerManagerV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &ZwlrVirtualPointerManagerV1,
            _: zwlr_virtual_pointer_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwlrVirtualPointerV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &ZwlrVirtualPointerV1,
            _: zwlr_virtual_pointer_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwpVirtualKeyboardManagerV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &ZwpVirtualKeyboardManagerV1,
            _: zwp_virtual_keyboard_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwpVirtualKeyboardV1, ()> for State {
        fn event(
            _: &mut Self,
            _: &ZwpVirtualKeyboardV1,
            _: zwp_virtual_keyboard_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    fn connect() -> Result<
        (
            wayland_client::globals::GlobalList,
            EventQueue<State>,
            State,
        ),
        String,
    > {
        let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
        let (globals, queue) = wayland_client::globals::registry_queue_init::<State>(&conn)
            .map_err(|e| format!("registry: {e}"))?;
        Ok((
            globals,
            queue,
            State {
                wins: HashMap::new(),
                handles: Vec::new(),
            },
        ))
    }

    fn activity(stream: bool) -> Result<(), String> {
        let (globals, mut queue, mut state) = connect()?;
        let qh = queue.handle();
        let manager: PikkoInputActivityManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| "this compositor does not offer pikko_input_activity_manager_v1 (is the trusted socket in WAYLAND_DISPLAY, and is this pikko-labwc?)".to_string())?;
        let act = manager.get_activity(&qh, ());
        act.get_last();
        // The roundtrip returns after the `last` answer was printed.
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("roundtrip: {e}"))?;
        if !stream {
            return Ok(());
        }
        loop {
            queue
                .blocking_dispatch(&mut state)
                .map_err(|e| format!("dispatch: {e}"))?;
        }
    }

    fn now_ms() -> u32 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u32)
            .unwrap_or(0)
    }

    fn virtual_pointer(
        globals: &wayland_client::globals::GlobalList,
        qh: &QueueHandle<State>,
    ) -> Result<ZwlrVirtualPointerV1, String> {
        let manager: ZwlrVirtualPointerManagerV1 = globals
            .bind(qh, 1..=2, ())
            .map_err(|_| "this compositor does not offer zwlr_virtual_pointer_manager_v1 (trusted socket only)".to_string())?;
        Ok(manager.create_virtual_pointer(None, qh, ()))
    }

    fn vptr_move(x: u32, y: u32, w: u32, h: u32) -> Result<(), String> {
        let (globals, mut queue, mut state) = connect()?;
        let qh = queue.handle();
        let ptr = virtual_pointer(&globals, &qh)?;
        ptr.motion_absolute(now_ms(), x, y, w, h);
        ptr.frame();
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("roundtrip: {e}"))?;
        ptr.destroy();
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("roundtrip: {e}"))?;
        Ok(())
    }

    /// `clean` is the milliseconds to hold before destroying the object and
    /// exiting normally; None sleeps until killed.
    fn hold_then(clean: Option<u64>) {
        match clean {
            Some(ms) => std::thread::sleep(Duration::from_millis(ms)),
            None => loop {
                std::thread::sleep(Duration::from_secs(3600));
            },
        }
    }

    fn vptr_hold(clean: Option<u64>) -> Result<(), String> {
        let (globals, mut queue, mut state) = connect()?;
        let qh = queue.handle();
        let ptr = virtual_pointer(&globals, &qh)?;
        ptr.button(now_ms(), 272, ButtonState::Pressed);
        ptr.frame();
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("roundtrip: {e}"))?;
        emit("held");
        hold_then(clean);
        ptr.destroy();
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("roundtrip: {e}"))?;
        emit("destroyed");
        Ok(())
    }

    /// The keymap the virtual keyboard sends: the system's us layout.
    const KEYMAP: &str = "xkb_keymap {\n\
        xkb_keycodes { include \"evdev+aliases(qwerty)\" };\n\
        xkb_types { include \"complete\" };\n\
        xkb_compat { include \"complete\" };\n\
        xkb_symbols { include \"pc+us\" };\n\
        };\n\0";

    fn vkbd_hold(keycode: u32, clean: Option<u64>) -> Result<(), String> {
        let (globals, mut queue, mut state) = connect()?;
        let qh = queue.handle();
        let seat: WlSeat = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| "no wl_seat".to_string())?;
        let manager: ZwpVirtualKeyboardManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| "this compositor does not offer zwp_virtual_keyboard_manager_v1 (trusted socket only)".to_string())?;
        let kbd = manager.create_virtual_keyboard(&seat, &qh, ());
        let path = std::env::temp_dir().join(format!("probe-keymap-{}", std::process::id()));
        std::fs::write(&path, KEYMAP).map_err(|e| format!("keymap file: {e}"))?;
        let file = std::fs::File::open(&path).map_err(|e| format!("keymap file: {e}"))?;
        let _ = std::fs::remove_file(&path);
        kbd.keymap(1, file.as_fd(), KEYMAP.len() as u32);
        kbd.key(now_ms(), keycode, 1);
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("roundtrip: {e}"))?;
        emit("held");
        hold_then(clean);
        kbd.destroy();
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("roundtrip: {e}"))?;
        emit("destroyed");
        Ok(())
    }

    fn num(arg: Option<&String>, what: &str) -> Result<u32, String> {
        arg.and_then(|a| a.parse().ok())
            .ok_or_else(|| format!("{what} wants a whole number"))
    }

    /// Optional trailing `clean MS`.
    fn clean_arg(rest: &[String]) -> Result<Option<u64>, String> {
        match rest {
            [] => Ok(None),
            [w, ms] if w == "clean" => ms
                .parse()
                .map(Some)
                .map_err(|_| "clean wants milliseconds".to_string()),
            _ => Err("expected `clean MS` or nothing".to_string()),
        }
    }

    fn toplevels() -> Result<(), String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
        let (globals, mut queue) = wayland_client::globals::registry_queue_init::<State>(&conn)
            .map_err(|e| format!("registry: {e}"))?;
        let qh = queue.handle();
        let manager: PikkoToplevelInfoManagerV1 = globals
            .bind(&qh, 1..=2, ())
            .map_err(|_| "this compositor does not offer pikko_toplevel_info_manager_v1 (is the trusted socket in WAYLAND_DISPLAY, and is this pikko-labwc?)".to_string())?;
        manager.subscribe();
        let mut state = State {
            wins: HashMap::new(),
            handles: Vec::new(),
        };
        loop {
            queue
                .blocking_dispatch(&mut state)
                .map_err(|e| format!("dispatch: {e}"))?;
        }
    }

    /// The handle of the window with `app`, once the compositor lists it.
    fn find_handle(
        queue: &mut EventQueue<State>,
        state: &mut State,
        app: &str,
    ) -> Result<ZwlrForeignToplevelHandleV1, String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            queue
                .roundtrip(state)
                .map_err(|e| format!("roundtrip: {e}"))?;
            if let Some(h) = state.handles.iter().find(|h| h.app_id == app && !h.closed) {
                return Ok(h.proxy.clone());
            }
            if Instant::now() > deadline {
                return Err(format!("no window with app id {app}"));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// What `shell_action` sends as the window.
    #[derive(PartialEq)]
    enum Target {
        Live,
        Closed,
        NotAWindow,
    }

    /// Sends window_action and reports the compositor's answer on stdout.
    fn shell_action(app: &str, action: u32, target: Target) -> Result<(), String> {
        use wayland_client::{Proxy, WEnum};
        let (globals, mut queue, mut state) = connect()?;
        let qh = queue.handle();
        let list: ZwlrForeignToplevelManagerV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|_| "this compositor does not offer zwlr_foreign_toplevel_manager_v1 (trusted socket only)".to_string())?;
        let ctl: PikkoShellControlManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| "this compositor does not offer pikko_shell_control_manager_v1 (is the trusted socket in WAYLAND_DISPLAY, and is this pikko-labwc?)".to_string())?;
        let handle = find_handle(&mut queue, &mut state, app)?;
        if target == Target::Closed {
            emit("ready");
            // Keep the handle; wait until its window has closed.
            loop {
                queue
                    .roundtrip(&mut state)
                    .map_err(|e| format!("roundtrip: {e}"))?;
                if state.handles.iter().any(|h| h.proxy == handle && h.closed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if target == Target::NotAWindow {
            // The typed request only takes a window handle: a second binding
            // of the same global sends the foreign-toplevel manager instead.
            let wrong: crate::not_a_window::client::pikko_shell_control_manager_v1::PikkoShellControlManagerV1 =
                globals
                    .bind(&qh, 1..=1, ())
                    .map_err(|_| "cannot bind pikko_shell_control_manager_v1 twice".to_string())?;
            wrong.window_action(&list, action);
        } else {
            // Any number, also one that is not an action (the error test).
            ctl.send_request(pikko_shell_control_manager_v1::Request::WindowAction {
                toplevel: handle.clone(),
                action: WEnum::from(action),
            })
            .map_err(|e| format!("send: {e}"))?;
        }
        // Two roundtrips: the second shows the connection is still alive.
        match queue
            .roundtrip(&mut state)
            .and_then(|_| queue.roundtrip(&mut state))
        {
            Ok(_) => emit("ok"),
            Err(DispatchError::Backend(WaylandError::Protocol(p))) => emit(&format!(
                "protocol_error code={} interface={}",
                p.code, p.object_interface
            )),
            Err(e) => return Err(format!("roundtrip: {e}")),
        }
        Ok(())
    }

    fn globals_list() -> Result<(), String> {
        let (globals, _queue, _state) = connect()?;
        globals.contents().with_list(|list| {
            for g in list {
                emit(&g.interface);
            }
        });
        Ok(())
    }

    /// Listens on `path` as a security-context socket and sleeps. Clients on
    /// it are what an ordinary app is: the compositor hides the private
    /// globals from them.
    fn sandbox_socket(path: &str) -> Result<(), String> {
        let (globals, mut queue, mut state) = connect()?;
        let qh = queue.handle();
        let manager: WpSecurityContextManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| "this compositor does not offer wp_security_context_manager_v1 (trusted socket only)".to_string())?;
        let _ = std::fs::remove_file(path);
        let listener = std::os::unix::net::UnixListener::bind(path)
            .map_err(|e| format!("cannot listen on {path}: {e}"))?;
        // The compositor stops serving the socket when our end of this pair closes.
        let (ours, theirs) =
            std::os::unix::net::UnixStream::pair().map_err(|e| format!("socketpair: {e}"))?;
        let ctx = manager.create_listener(listener.as_fd(), theirs.as_fd(), &qh, ());
        ctx.set_sandbox_engine("org.pikkoos.probe".to_string());
        ctx.commit();
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("roundtrip: {e}"))?;
        emit("ready");
        let _keep = (listener, ours, theirs);
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }

    /// `pap-provider` and `pap-consumer`: both sides of plutos_agent_v1.
    mod pap {
        use super::{emit, esc};
        use pap_schema::ring::{RingConsumer, RingProducer, WriteOutcome};
        use pap_schema::{
            Body, DEFAULT_RING_BYTES, HEADER_LEN, MAX_PART_BYTES, StringTable, decode_frame,
            encode_frame, encode_parts, pb, pb::ParamKind,
        };
        use pap_tree::{
            Action, Mirror, Node, NodeValue, ParamSpec, RectI, Risk, Role, States, UndoKind, diff,
        };
        use pikko_wl_protocols::plutos_agent::client::plutos_agent_admin_v1::PlutosAgentAdminV1;
        use pikko_wl_protocols::plutos_agent::client::plutos_agent_consumer_v1::{
            self, PlutosAgentConsumerV1,
        };
        use pikko_wl_protocols::plutos_agent::client::plutos_agent_provider_v1::PlutosAgentProviderV1;
        use pikko_wl_protocols::plutos_agent::client::plutos_agent_scene_handle_v1::PlutosAgentSceneHandleV1;
        use pikko_wl_protocols::plutos_agent::client::plutos_agent_scene_v1::{
            self, PlutosAgentSceneV1,
        };
        use prost::Message;
        use std::collections::VecDeque;
        use std::fs::File;
        use std::io::{BufRead, Write};
        use std::os::fd::{AsFd, FromRawFd, OwnedFd};
        use std::sync::mpsc;
        use std::time::Duration;
        use wayland_client::backend::WaylandError;
        use wayland_client::globals::{GlobalListContents, registry_queue_init};
        use wayland_client::protocol::wl_buffer::WlBuffer;
        use wayland_client::protocol::wl_callback::{self, WlCallback};
        use wayland_client::protocol::wl_compositor::WlCompositor;
        use wayland_client::protocol::wl_output::WlOutput;
        use wayland_client::protocol::wl_registry;
        use wayland_client::protocol::wl_shm::{self, WlShm};
        use wayland_client::protocol::wl_shm_pool::WlShmPool;
        use wayland_client::protocol::wl_surface::WlSurface;
        use wayland_client::{
            Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle, delegate_noop,
            event_created_child,
        };
        use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_manager_v1::ExtSessionLockManagerV1;
        use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_surface_v1::{
            self, ExtSessionLockSurfaceV1,
        };
        use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_v1::{
            self, ExtSessionLockV1,
        };
        use wayland_protocols::xdg::shell::client::xdg_popup::XdgPopup;
        use wayland_protocols::xdg::shell::client::xdg_positioner::{self, XdgPositioner};
        use wayland_protocols::xdg::shell::client::xdg_surface::{self, XdgSurface};
        use wayland_protocols::xdg::shell::client::xdg_toplevel::XdgToplevel;
        use wayland_protocols::xdg::shell::client::xdg_wm_base::{self, XdgWmBase};
        use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
            self, ZwlrLayerShellV1,
        };
        use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
            self, ZwlrLayerSurfaceV1,
        };

        const WIDTH: i32 = 200;
        const HEIGHT: i32 = 150;

        #[derive(Default)]
        struct Pap {
            /// The newest xdg_surface (or layer or lock surface) configure
            /// serial not yet acked.
            configure: Option<u32>,
            /// The size a lock surface was configured to.
            lock_size: (u32, u32),
            /// The session lock: locked, or refused (finished).
            locked: bool,
            lock_finished: bool,
            /// The consumer's scene handles.
            handles: Vec<PlutosAgentSceneHandleV1>,
            /// The consumer's `follow KEY`: the key, and each scene's ring as
            /// read since.
            follow: Option<String>,
            followed: Vec<Followed>,
            /// `pap-tree-provider`: the newest `observed` not yet acted on,
            /// and the invokes that came.
            observed: Option<bool>,
            keep_invokes: bool,
            invokes: Vec<Vec<u8>>,
            /// `pap-popup`: the newest configure serial not yet acked, by
            /// the xdg_surface's tag.
            tagged: std::collections::HashMap<u32, u32>,
        }

        /// One scene's ring, and the tree its frames make.
        struct Followed {
            handle: u32,
            ring: RingConsumer,
            tree: Mirror,
            /// What its node with the followed key was last called.
            said: String,
        }

        impl Followed {
            fn new(handle: u32, ring: RingConsumer) -> Followed {
                Followed {
                    handle,
                    ring,
                    tree: Mirror::new(),
                    said: String::new(),
                }
            }

            /// Reads what has come and prints `{"said":…}` for every frame
            /// that names the node with `key` anew: from that seq on, it is
            /// called so. Frames from before a snapshot are passed over.
            fn read(&mut self, key: &str) {
                for bytes in self.ring.read() {
                    let Ok(f) = decode_frame(&bytes, MAX_PART_BYTES) else {
                        emit("{\"unreadable\":true}");
                        continue;
                    };
                    let seq = f.header.seq;
                    if self.tree.apply(&f).is_err() {
                        continue;
                    }
                    let name = self
                        .tree
                        .iter()
                        .find(|n| n.key.as_deref() == Some(key))
                        .map(|n| n.name.clone())
                        .unwrap_or_default();
                    if name != self.said {
                        emit(&format!(
                            "{{\"said\":{{\"handle\":{},\"seq\":{seq},\"name\":{}}}}}",
                            self.handle,
                            esc(&name)
                        ));
                        self.said = name;
                    }
                }
            }
        }

        /// The answer to the sync sent right after invoke number `i`.
        impl Dispatch<WlCallback, u32> for Pap {
            fn event(
                _: &mut Self,
                _: &WlCallback,
                _: wl_callback::Event,
                i: &u32,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                emit(&format!("{{\"synced\":{i}}}"));
            }
        }

        impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Pap {
            fn event(
                _: &mut Self,
                _: &wl_registry::WlRegistry,
                _: wl_registry::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        delegate_noop!(Pap: ignore WlCompositor);
        delegate_noop!(Pap: ignore WlSurface);
        delegate_noop!(Pap: ignore WlShm);
        delegate_noop!(Pap: ignore WlShmPool);
        delegate_noop!(Pap: ignore WlBuffer);
        delegate_noop!(Pap: ignore XdgToplevel);
        delegate_noop!(Pap: ignore XdgPopup);
        delegate_noop!(Pap: XdgPositioner);
        delegate_noop!(Pap: ignore PlutosAgentProviderV1);
        delegate_noop!(Pap: ignore PlutosAgentSceneHandleV1);

        impl Dispatch<PlutosAgentAdminV1, ()> for Pap {
            fn event(
                _: &mut Self,
                _: &PlutosAgentAdminV1,
                event: <PlutosAgentAdminV1 as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                use pikko_wl_protocols::plutos_agent::client::plutos_agent_admin_v1::Event as E;
                // Version 3: the apps read now, NUL-terminated identities.
                if let E::Reading { apps, flags } = event {
                    let apps: Vec<String> = apps
                        .split(|b| *b == 0)
                        .filter(|s| !s.is_empty())
                        .map(|s| esc(&String::from_utf8_lossy(s)))
                        .collect();
                    emit(&format!(
                        "{{\"reading\":{{\"apps\":[{}],\"more\":{}}}}}",
                        apps.join(","),
                        flags & 1 == 1
                    ));
                }
            }
        }
        delegate_noop!(Pap: ignore WlOutput);
        delegate_noop!(Pap: ZwlrLayerShellV1);
        delegate_noop!(Pap: ExtSessionLockManagerV1);

        impl Dispatch<ZwlrLayerSurfaceV1, ()> for Pap {
            fn event(
                state: &mut Self,
                _: &ZwlrLayerSurfaceV1,
                event: zwlr_layer_surface_v1::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let zwlr_layer_surface_v1::Event::Configure { serial, .. } = event {
                    state.configure = Some(serial);
                }
            }
        }

        impl Dispatch<ExtSessionLockV1, ()> for Pap {
            fn event(
                state: &mut Self,
                _: &ExtSessionLockV1,
                event: ext_session_lock_v1::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    ext_session_lock_v1::Event::Locked => state.locked = true,
                    ext_session_lock_v1::Event::Finished => state.lock_finished = true,
                    _ => {}
                }
            }
        }

        impl Dispatch<ExtSessionLockSurfaceV1, ()> for Pap {
            fn event(
                state: &mut Self,
                _: &ExtSessionLockSurfaceV1,
                event: ext_session_lock_surface_v1::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let ext_session_lock_surface_v1::Event::Configure {
                    serial,
                    width,
                    height,
                } = event
                {
                    state.configure = Some(serial);
                    state.lock_size = (width, height);
                }
            }
        }

        impl Dispatch<XdgWmBase, ()> for Pap {
            fn event(
                _: &mut Self,
                wm: &XdgWmBase,
                event: xdg_wm_base::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let xdg_wm_base::Event::Ping { serial } = event {
                    wm.pong(serial);
                }
            }
        }

        impl Dispatch<XdgSurface, ()> for Pap {
            fn event(
                state: &mut Self,
                _: &XdgSurface,
                event: xdg_surface::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let xdg_surface::Event::Configure { serial } = event {
                    state.configure = Some(serial);
                }
            }
        }

        impl Dispatch<XdgSurface, u32> for Pap {
            fn event(
                state: &mut Self,
                _: &XdgSurface,
                event: xdg_surface::Event,
                tag: &u32,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let xdg_surface::Event::Configure { serial } = event {
                    state.tagged.insert(*tag, serial);
                }
            }
        }

        impl Dispatch<PlutosAgentSceneV1, ()> for Pap {
            fn event(
                state: &mut Self,
                _: &PlutosAgentSceneV1,
                event: plutos_agent_scene_v1::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                use plutos_agent_scene_v1::Event as E;
                match event {
                    // Every argument the event has is printed: the test
                    // checks that nothing names the consumer.
                    E::Observed { on, features } => {
                        emit(&format!(
                            "{{\"observed\":{{\"on\":{on},\"features\":{}}}}}",
                            esc(&features)
                        ));
                        state.observed = Some(on != 0);
                    }
                    E::Invoke { payload } => {
                        emit(&format!(
                            "{{\"invoke\":{{\"bytes\":{},\"hex\":\"{}\"}}}}",
                            payload.len(),
                            hex(&payload)
                        ));
                        if state.keep_invokes {
                            state.invokes.push(payload);
                        }
                    }
                    E::TeachAnchor {
                        request,
                        node_hi,
                        node_lo,
                    } => emit(&format!(
                        "{{\"teach_anchor\":{{\"request\":{request},\"node\":{}}}}}",
                        join(node_hi, node_lo)
                    )),
                    // Version 2: one chunk of the app's site list, its
                    // NUL-separated origins as a list.
                    E::Sites { chunk, flags } => {
                        let sites: Vec<String> = chunk
                            .split(|b| *b == 0)
                            .filter(|s| !s.is_empty())
                            .map(|s| esc(&String::from_utf8_lossy(s)))
                            .collect();
                        emit(&format!(
                            "{{\"sites\":{{\"flags\":{flags},\"bytes\":{},\"sites\":[{}]}}}}",
                            chunk.len(),
                            sites.join(",")
                        ));
                    }
                    _ => {}
                }
            }
        }

        /// The longest chunk of a site list (`set_sites`).
        const SITES_CHUNK_MAX: usize = 3072;

        /// `sites` in chunks of at most [`SITES_CHUNK_MAX`] bytes, NUL
        /// between origins, flags first (1) and last (2): what the shell
        /// sends (pikko-shell-core's `pap_rights::chunks`).
        fn site_chunks(sites: &[&str]) -> Vec<(Vec<u8>, u32)> {
            let mut out: Vec<Vec<u8>> = vec![Vec::new()];
            for s in sites {
                let last = out.last_mut().expect("one chunk");
                let more = if last.is_empty() {
                    s.len()
                } else {
                    s.len() + 1
                };
                if !last.is_empty() && last.len() + more > SITES_CHUNK_MAX {
                    out.push(Vec::new());
                }
                let last = out.last_mut().expect("one chunk");
                if !last.is_empty() {
                    last.push(0);
                }
                last.extend_from_slice(s.as_bytes());
            }
            let n = out.len();
            out.into_iter()
                .enumerate()
                .map(|(i, c)| (c, u32::from(i == 0) | if i + 1 == n { 2 } else { 0 }))
                .collect()
        }

        impl Dispatch<PlutosAgentConsumerV1, ()> for Pap {
            fn event(
                state: &mut Self,
                _: &PlutosAgentConsumerV1,
                event: plutos_agent_consumer_v1::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                use plutos_agent_consumer_v1::Event as E;
                match event {
                    E::SceneAdded {
                        scene_handle,
                        window_id,
                        app_id,
                        rights,
                        ring,
                        wake,
                        size,
                    } => {
                        // The ring must open with Task 19's own checks, and
                        // carry the frame the provider wrote.
                        let (opened, frame) =
                            match RingConsumer::open_sized(ring, wake, size as usize) {
                                Ok(mut c) => {
                                    let frames = c.read();
                                    let first = frames
                                        .first()
                                        .map(|f| {
                                            String::from_utf8_lossy(&f[HEADER_LEN.min(f.len())..])
                                                .into_owned()
                                        })
                                        .unwrap_or_default();
                                    let handle = scene_handle.id().protocol_id();
                                    state.followed.push(Followed::new(handle, c));
                                    ("ok".to_string(), first)
                                }
                                Err(e) => (e.to_string(), String::new()),
                            };
                        emit(&format!(
                            "{{\"scene_added\":{{\"handle\":{},\"window_id\":{window_id},\"app_id\":{},\"rights\":{rights},\"size\":{size},\"ring\":{},\"frame\":{}}}}}",
                            scene_handle.id().protocol_id(),
                            esc(&app_id),
                            esc(&opened),
                            esc(&frame)
                        ));
                        state.handles.push(scene_handle);
                    }
                    E::ShellSceneAdded {
                        scene_handle,
                        surface,
                        x,
                        y,
                        width,
                        height,
                        rights,
                        ring,
                        wake,
                        size,
                    } => {
                        let opened = match RingConsumer::open_sized(ring, wake, size as usize) {
                            Ok(c) => {
                                let handle = scene_handle.id().protocol_id();
                                state.followed.push(Followed::new(handle, c));
                                "ok".to_string()
                            }
                            Err(e) => e.to_string(),
                        };
                        emit(&format!(
                            "{{\"shell_scene_added\":{{\"handle\":{},\"surface\":{},\"place\":[{x},{y},{width},{height}],\"rights\":{rights},\"size\":{size},\"ring\":{}}}}}",
                            scene_handle.id().protocol_id(),
                            esc(&surface),
                            esc(&opened)
                        ));
                        state.handles.push(scene_handle);
                    }
                    E::ShellSceneGeometry {
                        scene_handle,
                        x,
                        y,
                        width,
                        height,
                    } => emit(&format!(
                        "{{\"shell_scene_geometry\":{{\"handle\":{},\"place\":[{x},{y},{width},{height}]}}}}",
                        scene_handle.id().protocol_id()
                    )),
                    E::SceneCommitted {
                        scene_handle,
                        seq_hi,
                        seq_lo,
                    } => emit(&format!(
                        "{{\"scene_committed\":{{\"handle\":{},\"seq\":{}}}}}",
                        scene_handle.id().protocol_id(),
                        join(seq_hi, seq_lo)
                    )),
                    E::SceneRemoved { scene_handle } => {
                        emit(&format!(
                            "{{\"scene_removed\":{{\"handle\":{}}}}}",
                            scene_handle.id().protocol_id()
                        ));
                        state.handles.retain(|h| h != &scene_handle);
                        let gone = scene_handle.id().protocol_id();
                        state.followed.retain(|f| f.handle != gone);
                        scene_handle.destroy();
                    }
                    E::SceneRights {
                        scene_handle,
                        rights,
                    } => emit(&format!(
                        "{{\"scene_rights\":{{\"handle\":{},\"rights\":{rights}}}}}",
                        scene_handle.id().protocol_id()
                    )),
                    E::InvokeRefused {
                        scene_handle,
                        reason,
                    } => emit(&format!(
                        "{{\"invoke_refused\":{{\"handle\":{},\"reason\":{}}}}}",
                        scene_handle.id().protocol_id(),
                        u32::from(reason)
                    )),
                    _ => {}
                }
            }

            event_created_child!(Pap, PlutosAgentConsumerV1, [
                plutos_agent_consumer_v1::EVT_SCENE_ADDED_OPCODE => (PlutosAgentSceneHandleV1, ()),
                plutos_agent_consumer_v1::EVT_SHELL_SCENE_ADDED_OPCODE => (PlutosAgentSceneHandleV1, ()),
            ]);
        }

        fn join(hi: u32, lo: u32) -> u64 {
            (u64::from(hi) << 32) | u64::from(lo)
        }

        fn hex(bytes: &[u8]) -> String {
            bytes.iter().map(|b| format!("{b:02x}")).collect()
        }

        fn unhex(s: &str) -> Result<Vec<u8>, String> {
            if !s.len().is_multiple_of(2) {
                return Err(format!("odd hex {s}"));
            }
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| format!("bad hex {s}")))
                .collect()
        }

        /// Lines from stdin, one command each. At end of input the channel
        /// stays empty and the probe keeps running.
        fn commands() -> mpsc::Receiver<String> {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines() {
                    let Ok(line) = line else { break };
                    if tx.send(line.trim().to_string()).is_err() {
                        break;
                    }
                }
            });
            rx
        }

        /// One roundtrip. A protocol error is printed and ends the probe
        /// normally (Ok(false)): the tests look for that line.
        fn roundtrip(queue: &mut EventQueue<Pap>, state: &mut Pap) -> Result<bool, String> {
            match queue.roundtrip(state) {
                Ok(_) => Ok(true),
                Err(DispatchError::Backend(WaylandError::Protocol(p))) => {
                    emit(&format!(
                        "protocol_error code={} interface={}",
                        p.code, p.object_interface
                    ));
                    Ok(false)
                }
                Err(e) => Err(format!("roundtrip: {e}")),
            }
        }

        fn memfd(name: &std::ffi::CStr, flags: libc::c_uint) -> Result<File, String> {
            // SAFETY: `name` is NUL-terminated; the result is checked and
            // owned exactly once.
            let fd = unsafe { libc::memfd_create(name.as_ptr(), flags | libc::MFD_CLOEXEC) };
            if fd < 0 {
                return Err(format!("memfd_create: {}", std::io::Error::last_os_error()));
            }
            // SAFETY: a fresh descriptor nothing else owns.
            Ok(File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
        }

        /// A sealable memfd of `size` bytes with exactly `seals` added.
        fn sealed_memfd(size: u64, seals: libc::c_int) -> Result<OwnedFd, String> {
            let f = memfd(c"probe-ring", libc::MFD_ALLOW_SEALING)?;
            f.set_len(size).map_err(|e| format!("set_len: {e}"))?;
            // SAFETY: plain fcntl on a descriptor we own.
            if seals != 0
                && unsafe {
                    libc::fcntl(
                        std::os::fd::AsRawFd::as_raw_fd(&f),
                        libc::F_ADD_SEALS,
                        seals,
                    )
                } != 0
            {
                return Err(format!("F_ADD_SEALS: {}", std::io::Error::last_os_error()));
            }
            Ok(f.into())
        }

        fn eventfd() -> Result<OwnedFd, String> {
            // SAFETY: no pointers; the result is checked and owned once.
            let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
            if fd < 0 {
                return Err(format!("eventfd: {}", std::io::Error::last_os_error()));
            }
            // SAFETY: a fresh descriptor nothing else owns.
            Ok(unsafe { OwnedFd::from_raw_fd(fd) })
        }

        /// The ring `kind` names: (producer if it is a real one, memfd, wake,
        /// the size to declare).
        fn make_ring(
            kind: &str,
            app: &str,
        ) -> Result<(Option<RingProducer>, OwnedFd, OwnedFd, u32), String> {
            let size = DEFAULT_RING_BYTES as u64;
            let all = libc::F_SEAL_SEAL | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK;
            let ring = match kind {
                "good" | "size-lie" | "pipe-wake" | "semaphore-wake" | "no-role" => {
                    let (mut p, memfd, wake) = RingProducer::create(DEFAULT_RING_BYTES)
                        .map_err(|e| format!("ring: {e}"))?;
                    let mut frame = vec![0u8; HEADER_LEN];
                    frame.extend_from_slice(format!("hello from {app}").as_bytes());
                    if !matches!(p.write(&frame), WriteOutcome::Written) {
                        return Err("the first frame did not fit the ring".to_string());
                    }
                    let (wake, declared) = match kind {
                        "size-lie" => (wake, size / 2),
                        "pipe-wake" => {
                            let mut fds = [0; 2];
                            // SAFETY: `fds` is a valid two-int array.
                            if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
                                return Err(format!("pipe2: {}", std::io::Error::last_os_error()));
                            }
                            // SAFETY: fresh descriptors owned once each.
                            let (r, _w) = unsafe {
                                (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
                            };
                            (r, size)
                        }
                        "semaphore-wake" => {
                            // SAFETY: no pointers; the result is checked
                            // and owned once.
                            let fd = unsafe {
                                libc::eventfd(
                                    0,
                                    libc::EFD_CLOEXEC | libc::EFD_NONBLOCK | libc::EFD_SEMAPHORE,
                                )
                            };
                            if fd < 0 {
                                return Err(format!(
                                    "eventfd: {}",
                                    std::io::Error::last_os_error()
                                ));
                            }
                            // SAFETY: a fresh descriptor nothing else owns.
                            (unsafe { OwnedFd::from_raw_fd(fd) }, size)
                        }
                        _ => (wake, size),
                    };
                    return Ok((Some(p), memfd, wake, declared as u32));
                }
                "unsealed" => sealed_memfd(size, 0)?,
                "growable" => sealed_memfd(size, libc::F_SEAL_SEAL | libc::F_SEAL_SHRINK)?,
                "shrinkable" => sealed_memfd(size, libc::F_SEAL_SEAL | libc::F_SEAL_GROW)?,
                "write-sealed" => sealed_memfd(size, all | libc::F_SEAL_WRITE)?,
                "odd-size" => {
                    let odd = size - 4096;
                    return Ok((None, sealed_memfd(odd, all)?, eventfd()?, odd as u32));
                }
                other => return Err(format!("unknown ring kind {other}")),
            };
            Ok((None, ring, eventfd()?, size as u32))
        }

        /// A WIDTH x HEIGHT opaque ARGB buffer.
        fn buffer(shm: &WlShm, qh: &QueueHandle<Pap>) -> Result<WlBuffer, String> {
            buffer_sized(shm, qh, WIDTH, HEIGHT)
        }

        /// An opaque ARGB buffer of `width` x `height`.
        fn buffer_sized(
            shm: &WlShm,
            qh: &QueueHandle<Pap>,
            width: i32,
            height: i32,
        ) -> Result<WlBuffer, String> {
            let stride = width * 4;
            let len = (stride * height) as usize;
            let mut f = memfd(c"probe-buffer", 0)?;
            let px: Vec<u8> = [0x40u8, 0x80, 0x20, 0xFF].repeat(len / 4);
            f.write_all(&px).map_err(|e| format!("buffer: {e}"))?;
            let pool = shm.create_pool(f.as_fd(), len as i32, qh, ());
            let buf =
                pool.create_buffer(0, width, height, stride, wl_shm::Format::Argb8888, qh, ());
            pool.destroy();
            Ok(buf)
        }

        /// Roundtrips until a configure arrives; false on a protocol error.
        fn await_configure(
            queue: &mut EventQueue<Pap>,
            state: &mut Pap,
        ) -> Result<Option<u32>, String> {
            loop {
                if !roundtrip(queue, state)? {
                    return Ok(None);
                }
                if let Some(serial) = state.configure.take() {
                    return Ok(Some(serial));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// Roundtrips until killed or a protocol error.
        fn hold(queue: &mut EventQueue<Pap>, state: &mut Pap) -> Result<(), String> {
            loop {
                if !roundtrip(queue, state)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }

        /// A layer-shell surface in `namespace`, with a scene made after the
        /// role and a good ring.
        pub fn layer(namespace: &str, mode: &str) -> Result<(), String> {
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap::default();
            let compositor: WlCompositor = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| "no wl_compositor".to_string())?;
            let shm: WlShm = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| "no wl_shm".to_string())?;
            let shell: ZwlrLayerShellV1 = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| "no zwlr_layer_shell_v1".to_string())?;
            let provider: PlutosAgentProviderV1 = globals.bind(&qh, 1..=1, ()).map_err(|_| {
                "this compositor does not offer plutos_agent_provider_v1".to_string()
            })?;
            let surface = compositor.create_surface(&qh, ());
            let early = (mode == "early-again").then(|| provider.get_scene(&surface, &qh, ()));
            let layer = shell.get_layer_surface(
                &surface,
                None,
                zwlr_layer_shell_v1::Layer::Top,
                namespace.to_string(),
                &qh,
                (),
            );
            layer.set_size(WIDTH as u32, HEIGHT as u32);
            let scene = early.unwrap_or_else(|| provider.get_scene(&surface, &qh, ()));
            let (_producer, ring, wake, size) = make_ring("good", namespace)?;
            scene.set_ring(ring.as_fd(), wake.as_fd(), size);
            surface.commit();
            let Some(serial) = await_configure(&mut queue, &mut state)? else {
                return Ok(());
            };
            layer.ack_configure(serial);
            let buf = buffer(&shm, &qh)?;
            surface.attach(Some(&buf), 0, 0);
            surface.damage_buffer(0, 0, WIDTH, HEIGHT);
            surface.commit();
            if !roundtrip(&mut queue, &mut state)? {
                return Ok(());
            }
            emit("{\"mapped\":true}");
            if mode == "again" || mode == "early-again" {
                let _again = provider.get_scene(&surface, &qh, ());
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                emit("{\"again\":\"accepted\"}");
            }
            hold(&mut queue, &mut state)
        }

        /// One layer surface of the shell, with a scene and a ring.
        struct ShellSurface {
            surface: WlSurface,
            layer: ZwlrLayerSurfaceV1,
            scene: PlutosAgentSceneV1,
            /// Keeps the memfd's frame there.
            _ring: Option<RingProducer>,
            at: (i32, i32),
            size: (i32, i32),
        }

        struct ShellSide {
            queue: EventQueue<Pap>,
            state: Pap,
            compositor: WlCompositor,
            shm: WlShm,
            shell: ZwlrLayerShellV1,
            provider: PlutosAgentProviderV1,
            namespace: String,
        }

        impl ShellSide {
            /// False once the connection has had a protocol error.
            fn turn(&mut self) -> Result<bool, String> {
                roundtrip(&mut self.queue, &mut self.state)
            }

            /// The layer role on a new surface, at the screen's top left
            /// corner, and its scene; no ring and no buffer yet.
            fn role(&mut self) -> (WlSurface, ZwlrLayerSurfaceV1, PlutosAgentSceneV1) {
                let qh = self.queue.handle();
                let surface = self.compositor.create_surface(&qh, ());
                let layer = self.shell.get_layer_surface(
                    &surface,
                    None,
                    zwlr_layer_shell_v1::Layer::Top,
                    self.namespace.clone(),
                    &qh,
                    (),
                );
                layer.set_size(WIDTH as u32, HEIGHT as u32);
                let scene = self.provider.get_scene(&surface, &qh, ());
                (surface, layer, scene)
            }

            /// Commits, acks the configure and shows `size` at `at`. None
            /// after a protocol error.
            fn show(
                &mut self,
                surface: &WlSurface,
                layer: &ZwlrLayerSurfaceV1,
                at: (i32, i32),
                size: (i32, i32),
                seq: Option<(&PlutosAgentSceneV1, u64)>,
            ) -> Result<Option<()>, String> {
                use zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity};
                // labwc configures a surface that comes back only if its
                // state changed, and wlroots keeps the state over an unmap:
                // this one request counts as a change even when it isn't.
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                layer.set_size(size.0 as u32, size.1 as u32);
                layer.set_anchor(Anchor::Top | Anchor::Left);
                layer.set_exclusive_zone(-1);
                layer.set_margin(at.1, 0, 0, at.0);
                self.state.configure = None;
                surface.commit();
                let Some(serial) = await_configure(&mut self.queue, &mut self.state)? else {
                    return Ok(None);
                };
                layer.ack_configure(serial);
                let buf = buffer_sized(&self.shm, &self.queue.handle(), size.0, size.1)?;
                surface.attach(Some(&buf), 0, 0);
                surface.damage_buffer(0, 0, size.0, size.1);
                if let Some((scene, n)) = seq {
                    scene.commit((n >> 32) as u32, n as u32);
                }
                surface.commit();
                let shown = self.turn()?;
                // Its pixels are in the compositor's own copy by now. Kept,
                // it would hold a descriptor there for every showing.
                buf.destroy();
                Ok(shown.then_some(()))
            }

            /// A surface with its scene and a `kind` ring, on screen.
            fn surface(&mut self, kind: &str) -> Result<Option<ShellSurface>, String> {
                let (surface, layer, scene) = self.role();
                let (ring, memfd, wake, size) = make_ring(kind, &self.namespace.clone())?;
                scene.set_ring(memfd.as_fd(), wake.as_fd(), size);
                let shown = self.show(&surface, &layer, (0, 0), (WIDTH, HEIGHT), None)?;
                Ok(shown.map(|()| ShellSurface {
                    surface,
                    layer,
                    scene,
                    _ring: ring,
                    at: (0, 0),
                    size: (WIDTH, HEIGHT),
                }))
            }
        }

        impl ShellSurface {
            fn destroy(self) {
                self.scene.destroy();
                self.layer.destroy();
                self.surface.destroy();
            }
        }

        /// The shell's side of one of its surfaces, driven from stdin.
        pub fn shell_surface(namespace: &str) -> Result<(), String> {
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut me = ShellSide {
                compositor: globals
                    .bind(&qh, 1..=4, ())
                    .map_err(|_| "no wl_compositor".to_string())?,
                shm: globals
                    .bind(&qh, 1..=1, ())
                    .map_err(|_| "no wl_shm".to_string())?,
                shell: globals
                    .bind(&qh, 1..=4, ())
                    .map_err(|_| "no zwlr_layer_shell_v1".to_string())?,
                provider: globals.bind(&qh, 1..=1, ()).map_err(|_| {
                    "this compositor does not offer plutos_agent_provider_v1".to_string()
                })?,
                namespace: namespace.to_string(),
                queue,
                state: Pap::default(),
            };
            let Some(mut s) = me.surface("good")? else {
                return Ok(());
            };
            emit("{\"mapped\":true}");
            let rx = commands();
            loop {
                while let Ok(cmd) = rx.try_recv() {
                    let words: Vec<&str> = cmd.split_whitespace().collect();
                    let n = |i: usize| -> Result<i32, String> {
                        words
                            .get(i)
                            .and_then(|w| w.parse().ok())
                            .ok_or_else(|| format!("bad number in `{cmd}`"))
                    };
                    let mut ok = true;
                    match words.first().copied().unwrap_or("") {
                        "seq" => s.scene.commit(0, n(1)? as u32),
                        "surface-commit" => s.surface.commit(),
                        // Where the surface is: its margins, with no new size.
                        "move" => {
                            s.at = (n(1)?, n(2)?);
                            s.layer.set_margin(s.at.1, 0, 0, s.at.0);
                            s.surface.commit();
                        }
                        // A new size, and the seq of the frame that has it.
                        "size" => {
                            s.size = (n(1)?, n(2)?);
                            let seq = Some((&s.scene, n(3)? as u64));
                            ok = me.show(&s.surface, &s.layer, s.at, s.size, seq)?.is_some();
                        }
                        "unmap" => {
                            s.surface.attach(None, 0, 0);
                            s.surface.commit();
                        }
                        "remap" => {
                            ok = me.show(&s.surface, &s.layer, s.at, s.size, None)?.is_some();
                        }
                        // N times: gone and shown again, on the same scene.
                        "unmap-rounds" => {
                            for _ in 0..n(1)? {
                                s.surface.attach(None, 0, 0);
                                s.surface.commit();
                                ok = me.turn()?
                                    && me.show(&s.surface, &s.layer, s.at, s.size, None)?.is_some();
                                if !ok {
                                    break;
                                }
                            }
                        }
                        // N times: a new surface, role, scene and ring.
                        "rounds" => {
                            for _ in 0..n(1)? {
                                s.destroy();
                                let Some(next) = me.surface("good")? else {
                                    return Ok(());
                                };
                                s = next;
                            }
                        }
                        // What the shell can get wrong, each on its own
                        // surface or on the one that is up.
                        "late-ring" => {
                            let (surface, layer, scene) = me.role();
                            surface.commit();
                            ok = me.turn()?;
                            layer.destroy();
                            let (_ring, memfd, wake, size) = make_ring("good", namespace)?;
                            scene.set_ring(memfd.as_fd(), wake.as_fd(), size);
                            scene.commit(0, 1);
                            surface.commit();
                            ok = ok && me.turn()?;
                            scene.destroy();
                            surface.destroy();
                        }
                        "second-scene" => {
                            let again = me.provider.get_scene(&s.surface, &me.queue.handle(), ());
                            let (_ring, memfd, wake, size) = make_ring("good", namespace)?;
                            again.set_ring(memfd.as_fd(), wake.as_fd(), size);
                            again.commit(0, 99);
                            s.surface.commit();
                            ok = me.turn()?;
                            again.destroy();
                        }
                        "bad-ring" => {
                            let kind = words.get(1).ok_or("bad-ring KIND")?;
                            match me.surface(kind)? {
                                Some(bad) => bad.destroy(),
                                None => return Ok(()),
                            }
                        }
                        "ring-again" => {
                            let (_ring, memfd, wake, size) = make_ring("good", namespace)?;
                            s.scene.set_ring(memfd.as_fd(), wake.as_fd(), size);
                        }
                        _ => {
                            emit(&format!("{{\"unknown\":{}}}", esc(&cmd)));
                            continue;
                        }
                    }
                    if !ok || !me.turn()? {
                        return Ok(());
                    }
                    emit(&format!("{{\"done\":{}}}", esc(words[0])));
                }
                if !me.turn()? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// Locks the session with one lock surface whose scene was made
        /// before the role and given its ring after it.
        pub fn lock() -> Result<(), String> {
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap::default();
            let compositor: WlCompositor = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| "no wl_compositor".to_string())?;
            let shm: WlShm = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| "no wl_shm".to_string())?;
            let output: WlOutput = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| "no wl_output".to_string())?;
            let manager: ExtSessionLockManagerV1 = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| "no ext_session_lock_manager_v1".to_string())?;
            let provider: PlutosAgentProviderV1 = globals.bind(&qh, 1..=1, ()).map_err(|_| {
                "this compositor does not offer plutos_agent_provider_v1".to_string()
            })?;
            let lock = manager.lock(&qh, ());
            let surface = compositor.create_surface(&qh, ());
            let scene = provider.get_scene(&surface, &qh, ());
            let lock_surface = lock.get_lock_surface(&surface, &output, &qh, ());
            let (_producer, ring, wake, size) = make_ring("good", "lock")?;
            scene.set_ring(ring.as_fd(), wake.as_fd(), size);
            let Some(serial) = await_configure(&mut queue, &mut state)? else {
                return Ok(());
            };
            lock_surface.ack_configure(serial);
            let (w, h) = state.lock_size;
            let buf = buffer_sized(&shm, &qh, w as i32, h as i32)?;
            surface.attach(Some(&buf), 0, 0);
            surface.damage_buffer(0, 0, w as i32, h as i32);
            surface.commit();
            while !state.locked {
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                if state.lock_finished {
                    emit("{\"lock_finished\":true}");
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            emit("{\"locked\":true}");
            let rx = commands();
            loop {
                if let Ok(cmd) = rx.try_recv() {
                    if cmd == "unlock" {
                        lock.unlock_and_destroy();
                        if !roundtrip(&mut queue, &mut state)? {
                            return Ok(());
                        }
                        emit("{\"unlocked\":true}");
                        return Ok(());
                    }
                    emit(&format!("{{\"unknown\":{}}}", esc(&cmd)));
                }
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// The shell's side: sets rights from stdin commands.
        pub fn admin() -> Result<(), String> {
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap::default();
            // Version 3 (reading) unless PROBE_PAP_ADMIN_VERSION says less.
            let most = std::env::var("PROBE_PAP_ADMIN_VERSION")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(3);
            let admin: PlutosAgentAdminV1 = globals.bind(&qh, 1..=most, ()).map_err(|_| {
                "this compositor does not offer plutos_agent_admin_v1 (the shell only)".to_string()
            })?;
            if !roundtrip(&mut queue, &mut state)? {
                return Ok(());
            }
            emit(&format!(
                "{{\"bound\":true,\"version\":{}}}",
                admin.version()
            ));
            let rx = commands();
            loop {
                while let Ok(cmd) = rx.try_recv() {
                    let words: Vec<&str> = cmd.split_whitespace().collect();
                    let verb = match words.as_slice() {
                        ["set", app, rights, flags] => {
                            let rights =
                                rights.parse().map_err(|_| format!("bad rights {rights}"))?;
                            let flags = flags.parse().map_err(|_| format!("bad flags {flags}"))?;
                            admin.set_rights(app.to_string(), rights, flags);
                            "set"
                        }
                        ["clear", app] => {
                            admin.clear(app.to_string());
                            "clear"
                        }
                        ["sites", app, list] => {
                            let sites: Vec<&str> = match *list {
                                "-" => Vec::new(),
                                l => l.split(',').filter(|s| !s.is_empty()).collect(),
                            };
                            for (chunk, flags) in site_chunks(&sites) {
                                admin.set_sites(app.to_string(), chunk, flags);
                            }
                            "sites"
                        }
                        ["sites-chunk", app, flags, text] => {
                            let flags = flags.parse().map_err(|_| format!("bad flags {flags}"))?;
                            let chunk = match *text {
                                "-" => Vec::new(),
                                "big" => vec![b'a'; SITES_CHUNK_MAX + 1],
                                t => t.replace(',', "\0").into_bytes(),
                            };
                            admin.set_sites(app.to_string(), chunk, flags);
                            "sites-chunk"
                        }
                        _ => {
                            emit(&format!("{{\"unknown\":{}}}", esc(&cmd)));
                            continue;
                        }
                    };
                    if !roundtrip(&mut queue, &mut state)? {
                        return Ok(());
                    }
                    emit(&format!("{{\"done\":{}}}", esc(verb)));
                }
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        pub fn provider(app: &str, kind: &str) -> Result<(), String> {
            match kind {
                "reference" => return reference(app, false),
                "broken" => return reference(app, true),
                _ => {}
            }
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap::default();
            let compositor: WlCompositor = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| "no wl_compositor".to_string())?;
            let shm: WlShm = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| "no wl_shm".to_string())?;
            let wm: XdgWmBase = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| "no xdg_wm_base".to_string())?;
            // Version 2 (sites) unless PROBE_PAP_VERSION says 1.
            let most = if std::env::var("PROBE_PAP_VERSION").as_deref() == Ok("1") {
                1
            } else {
                2
            };
            let provider: PlutosAgentProviderV1 =
                globals.bind(&qh, 1..=most, ()).map_err(|_| {
                    "this compositor does not offer plutos_agent_provider_v1".to_string()
                })?;

            let surface = compositor.create_surface(&qh, ());
            let xdg = wm.get_xdg_surface(&surface, &qh, ());
            let top = xdg.get_toplevel(&qh, ());
            top.set_app_id(app.to_string());
            top.set_title("PapProbe".to_string());
            // `no-role`: the scene is on a surface that is no window.
            let bare = compositor.create_surface(&qh, ());
            let scene =
                provider.get_scene(if kind == "no-role" { &bare } else { &surface }, &qh, ());
            scene.hello("text_delta,snapshot_parts".to_string());
            // The producer stays alive so the memfd's frame stays there.
            let (_producer, ring, wake, size) = make_ring(kind, app)?;
            scene.set_ring(ring.as_fd(), wake.as_fd(), size);
            surface.commit();

            // The first configure, then the buffer: the window maps.
            loop {
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                if let Some(serial) = state.configure.take() {
                    xdg.ack_configure(serial);
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let buf = buffer(&shm, &qh)?;
            surface.attach(Some(&buf), 0, 0);
            surface.damage_buffer(0, 0, WIDTH, HEIGHT);
            surface.commit();
            if !roundtrip(&mut queue, &mut state)? {
                return Ok(());
            }
            emit("{\"mapped\":true}");

            let rx = commands();
            loop {
                while let Ok(cmd) = rx.try_recv() {
                    let mut words = cmd.split_whitespace();
                    let reply = match (words.next(), words.next()) {
                        (Some("seq"), Some(n)) => {
                            let n: u64 = n.parse().map_err(|_| format!("bad seq {n}"))?;
                            scene.commit((n >> 32) as u32, n as u32);
                            format!("{{\"seq_sent\":{n}}}")
                        }
                        (Some("surface-commit"), None) => {
                            surface.commit();
                            "{\"surface_committed\":true}".to_string()
                        }
                        (Some("fullscreen"), Some(on)) => {
                            if on == "on" {
                                top.set_fullscreen(None);
                            } else {
                                top.unset_fullscreen();
                            }
                            surface.commit();
                            format!("{{\"fullscreen\":{}}}", esc(on))
                        }
                        (Some("seq-commit-seq"), Some(a)) => {
                            let a: u64 = a.parse().map_err(|_| format!("bad seq {a}"))?;
                            let b: u64 = words
                                .next()
                                .and_then(|b| b.parse().ok())
                                .ok_or("seq-commit-seq wants two seqs")?;
                            // One flush: the second commit request reaches
                            // the compositor before it has answered anything.
                            scene.commit((a >> 32) as u32, a as u32);
                            surface.commit();
                            scene.commit((b >> 32) as u32, b as u32);
                            format!("{{\"seq_commit_seq\":[{a},{b}]}}")
                        }
                        (Some("unmap"), None) => {
                            surface.attach(None, 0, 0);
                            surface.commit();
                            "{\"unmapped\":true}".to_string()
                        }
                        (Some("remap"), None) => {
                            // As at the start: an empty commit, the
                            // configure, then the buffer.
                            state.configure = None;
                            surface.commit();
                            loop {
                                if !roundtrip(&mut queue, &mut state)? {
                                    return Ok(());
                                }
                                if let Some(serial) = state.configure.take() {
                                    xdg.ack_configure(serial);
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(20));
                            }
                            surface.attach(Some(&buf), 0, 0);
                            surface.damage_buffer(0, 0, WIDTH, HEIGHT);
                            surface.commit();
                            "{\"mapped\":true}".to_string()
                        }
                        _ => format!("{{\"unknown\":{}}}", esc(&cmd)),
                    };
                    if !roundtrip(&mut queue, &mut state)? {
                        return Ok(());
                    }
                    emit(&reply);
                }
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// A toolkit's side of a ring: its tree, its string table and its
        /// seqs, and whether a frame was dropped since the last snapshot.
        struct TreeApp {
            ring: RingProducer,
            tree: Mirror,
            strings: StringTable,
            seq: u64,
            on: bool,
            behind: bool,
            bytes: usize,
            dropped: u32,
            snapshots: u32,
        }

        const STATUS: u64 = 4;
        const ROWS: u64 = 40;

        impl TreeApp {
            fn new(ring: RingProducer, says: &str) -> TreeApp {
                let at = |y| {
                    Some(RectI {
                        x: 10,
                        y,
                        w: 100,
                        h: 20,
                    })
                };
                let mut nodes = vec![
                    Node {
                        name: says.into(),
                        bounds: Some(RectI {
                            x: 0,
                            y: 0,
                            w: WIDTH,
                            h: HEIGHT,
                        }),
                        children: (2..=STATUS + ROWS).collect(),
                        ..Node::new(1, Role::Window)
                    },
                    Node {
                        name: "New note".into(),
                        key: Some("notes.new".into()),
                        states: States::ENABLED,
                        bounds: at(10),
                        actions: vec![1],
                        ..Node::new(2, Role::Button)
                    },
                    Node {
                        name: "Body".into(),
                        key: Some("body".into()),
                        value: Some(NodeValue::Text(format!("the text of {says}"))),
                        bounds: at(40),
                        ..Node::new(3, Role::MultilineTextInput)
                    },
                    Node {
                        name: "ready".into(),
                        key: Some("status".into()),
                        bounds: at(70),
                        ..Node::new(STATUS, Role::Label)
                    },
                ];
                nodes.extend((1..=ROWS).map(|i| Node {
                    name: format!("row {i}"),
                    ..Node::new(STATUS + i, Role::ListItem)
                }));
                TreeApp {
                    ring,
                    tree: Mirror::from_tree(0, 1, nodes, None),
                    strings: StringTable::default(),
                    seq: 0,
                    on: false,
                    behind: true,
                    bytes: 0,
                    dropped: 0,
                    snapshots: 0,
                }
            }

            /// The tree with each node's name as `name` gives it.
            fn renamed(&self, name: impl Fn(&Node) -> Option<String>) -> Mirror {
                let nodes = self
                    .tree
                    .iter()
                    .map(|n| Node {
                        name: name(n).unwrap_or_else(|| n.name.clone()),
                        ..n.clone()
                    })
                    .collect();
                Mirror::from_tree(0, 1, nodes, None)
            }

            /// The tree with every node but the root `dy` points higher.
            fn scrolled(&self, dy: i32) -> Mirror {
                let nodes = self
                    .tree
                    .iter()
                    .map(|n| {
                        let mut n = n.clone();
                        if n.id != 1
                            && let Some(b) = &mut n.bounds
                        {
                            b.y = b.y.saturating_sub(dy);
                        }
                        n
                    })
                    .collect();
                Mirror::from_tree(0, 1, nodes, None)
            }

            fn status(&mut self, name: &str) {
                let next = self.renamed(|n| (n.id == STATUS).then(|| name.to_string()));
                self.change(next);
            }

            /// The tree is `next` now: a diff, if one can be sent.
            fn change(&mut self, next: Mirror) {
                if self.on && !self.behind {
                    let d = diff(&self.tree, &next, &mut self.strings);
                    self.frame(&Body::Diff(d));
                }
                self.tree = next;
            }

            fn frame(&mut self, body: &Body) {
                let f = encode_frame(self.seq + 1, self.seq, body);
                self.bytes += f.len();
                match self.ring.write(&f) {
                    WriteOutcome::Written => self.seq += 1,
                    _ => {
                        self.dropped += 1;
                        self.behind = true;
                    }
                }
            }

            /// A whole snapshot, each part tried until the consumer has made
            /// room (for at most 10 s).
            fn snapshot(&mut self) -> Result<(), String> {
                let until = std::time::Instant::now() + Duration::from_secs(10);
                let parts = self.tree.to_snapshot(&mut self.strings);
                for f in encode_parts(self.seq + 1, &parts) {
                    while !matches!(self.ring.write_part(&f), WriteOutcome::Written) {
                        if std::time::Instant::now() >= until {
                            return Err("nobody reads the ring".to_string());
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    self.seq += 1;
                }
                self.snapshots += 1;
                self.behind = false;
                Ok(())
            }
        }

        /// A window like an app's, with the tree of a `TreeApp` in its
        /// scene's ring.
        pub fn tree_provider(app: &str, title: &str, says: &str) -> Result<(), String> {
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap {
                keep_invokes: true,
                ..Pap::default()
            };
            let no = |what: &str| format!("no {what}");
            let compositor: WlCompositor = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| no("wl_compositor"))?;
            let shm: WlShm = globals.bind(&qh, 1..=1, ()).map_err(|_| no("wl_shm"))?;
            let wm: XdgWmBase = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| no("xdg_wm_base"))?;
            let provider: PlutosAgentProviderV1 = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| no("plutos_agent_provider_v1"))?;
            let surface = compositor.create_surface(&qh, ());
            let xdg = wm.get_xdg_surface(&surface, &qh, ());
            let top = xdg.get_toplevel(&qh, ());
            top.set_app_id(app.to_string());
            top.set_title(title.to_string());
            let scene = provider.get_scene(&surface, &qh, ());
            scene.hello("text_delta,snapshot_parts".to_string());
            let (ring, memfd, wake) =
                RingProducer::create(DEFAULT_RING_BYTES).map_err(|e| format!("ring: {e}"))?;
            scene.set_ring(memfd.as_fd(), wake.as_fd(), DEFAULT_RING_BYTES as u32);
            surface.commit();
            let Some(serial) = await_configure(&mut queue, &mut state)? else {
                return Ok(());
            };
            xdg.ack_configure(serial);
            let buf = buffer(&shm, &qh)?;
            surface.attach(Some(&buf), 0, 0);
            surface.damage_buffer(0, 0, WIDTH, HEIGHT);
            surface.commit();
            if !roundtrip(&mut queue, &mut state)? {
                return Ok(());
            }
            emit("{\"mapped\":true}");

            let mut t = TreeApp::new(ring, says);
            let mut presses = 0;
            let mut mute = false;
            let rx = commands();
            let commit = |t: &TreeApp| scene.commit((t.seq >> 32) as u32, t.seq as u32);
            loop {
                if let Some(on) = state.observed.take() {
                    t.on = on;
                    // Observed again: the whole tree again.
                    t.behind = true;
                }
                if let Some(serial) = state.configure.take() {
                    xdg.ack_configure(serial);
                }
                let mut show = false;
                for payload in std::mem::take(&mut state.invokes) {
                    let Ok(inv) = pb::Invoke::decode(payload.as_slice()) else {
                        continue;
                    };
                    emit(&format!(
                        "{{\"pressed\":{{\"node\":{},\"request\":{}}}}}",
                        inv.node.unwrap_or(0),
                        inv.request_id
                    ));
                    if mute {
                        continue;
                    }
                    presses += 1;
                    t.status(&format!("pressed {presses}"));
                    t.frame(&Body::InvokeResult(pb::InvokeResult {
                        request_id: inv.request_id,
                        status: pb::InvokeStatus::Done as i32,
                        result_seq: t.seq,
                        ..Default::default()
                    }));
                    show = true;
                }
                while let Ok(cmd) = rx.try_recv() {
                    let (verb, rest) = cmd.split_once(' ').unwrap_or((cmd.as_str(), ""));
                    match verb {
                        "rename" => {
                            t.status(rest);
                            show = true;
                        }
                        "rename-held" => {
                            t.status(rest);
                            commit(&t);
                        }
                        "scroll" => {
                            let dy: i32 = rest.trim().parse().map_err(|_| "scroll DY")?;
                            let next = t.scrolled(dy);
                            t.change(next);
                            show = true;
                        }
                        "show" => show = true,
                        "mute" => mute = true,
                        "flood" => {
                            let want: usize = rest.parse().map_err(|_| "flood BYTES")?;
                            (t.bytes, t.dropped, t.snapshots) = (0, 0, 0);
                            let (mut sent, mut round) = (0, 0u64);
                            while sent < want {
                                round += 1;
                                let before = t.bytes;
                                let next = t.renamed(|n| {
                                    (n.id > STATUS).then(|| {
                                        format!("row {} {round:08} {}", n.id, "x".repeat(60))
                                    })
                                });
                                t.change(next);
                                // What a dropped frame would have been counts
                                // too: the app did that much.
                                sent += (t.bytes - before).max(4000);
                                if t.behind && round.is_multiple_of(64) {
                                    t.snapshot()?;
                                }
                                if round.is_multiple_of(16) {
                                    commit(&t);
                                    surface.commit();
                                    if !roundtrip(&mut queue, &mut state)? {
                                        return Ok(());
                                    }
                                }
                            }
                            if t.behind {
                                t.snapshot()?;
                            }
                            show = true;
                            emit(&format!(
                                "{{\"flooded\":{{\"bytes\":{sent},\"dropped\":{},\"snapshots\":{}}}}}",
                                t.dropped, t.snapshots
                            ));
                        }
                        "names" => {
                            let names: Vec<String> =
                                t.tree.iter().skip(1).map(|n| esc(&n.name)).collect();
                            emit(&format!("{{\"names\":[{}]}}", names.join(",")));
                        }
                        _ => {
                            emit(&format!("{{\"unknown\":{}}}", esc(&cmd)));
                            continue;
                        }
                    }
                    emit(&format!("{{\"done\":{}}}", esc(verb)));
                }
                if t.on && t.behind {
                    t.snapshot()?;
                    show = true;
                }
                if show {
                    commit(&t);
                    surface.commit();
                }
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// The reference provider's node ids. The item's id changes with
        /// each `conf.replace`, to one never used before.
        mod rid {
            pub const ROOT: u64 = 1;
            pub const COUNTER: u64 = 2;
            pub const COUNT: u64 = 3;
            pub const TEXT: u64 = 4;
            pub const SECRET: u64 = 5;
            pub const CUSTOM: u64 = 6;
            pub const LABEL: u64 = 7;
            pub const FIRST_ITEM: u64 = 8;
            pub const TICK: u64 = 9;
            pub const STATUS: u64 = 10;
            pub const LONG: u64 = 11;
            pub const ROWS: u64 = 12;
            pub const FIRST_ROW: u64 = 100;
            pub const FIRST_NEW: u64 = 1000;
        }
        const REF_ROWS: u64 = 40;
        /// What the secure field holds, and what the conformance app looks
        /// for in every frame (core/pap-conformance/README.md).
        const REF_SECRET: &str = "conformance-secret-7f3a";
        /// Bytes one flood round is counted as (40 rows of about 90).
        const FLOOD_ROUND: f64 = 3600.0;
        const FLOOD_ROUNDS_PER_TURN: u32 = 16;

        enum Verdict {
            Done,
            Refused(&'static str),
        }

        /// The Rust reference provider: the window the conformance app
        /// checks (core/pap-conformance/README.md, "The target"), with what a
        /// toolkit's provider keeps: its tree as last sent, its string table,
        /// its seqs, and the frames waiting for room in the ring.
        struct RefApp {
            ring: RingProducer,
            /// The tree as the consumer has it (or will, once the queue is
            /// written).
            tree: Mirror,
            strings: StringTable,
            /// The newest seq given to a frame, and the newest written.
            seq: u64,
            written: u64,
            /// Encoded frames in stream order; true for snapshot parts,
            /// which wait for room instead of being dropped.
            queue: VecDeque<(Vec<u8>, bool)>,
            on: bool,
            /// A frame was dropped, or the consumer is new: a snapshot is
            /// due.
            behind: bool,
            /// A frame was dropped since the last snapshot was queued.
            dropped: bool,
            /// It has been observed at least once.
            observed_before: bool,
            broken: bool,
            count: u64,
            text: String,
            label: String,
            item: u64,
            next_id: u64,
            tick: u64,
            ticking: Option<std::time::Instant>,
            status: String,
            rows: Vec<String>,
            /// A flood under way: rounds left, and its token.
            flood: Option<(u64, String)>,
            round: u64,
        }

        impl RefApp {
            fn new(ring: RingProducer, broken: bool) -> RefApp {
                let mut app = RefApp {
                    ring,
                    tree: Mirror::new(),
                    strings: StringTable::default(),
                    seq: 0,
                    written: 0,
                    queue: VecDeque::new(),
                    on: false,
                    behind: true,
                    dropped: false,
                    observed_before: false,
                    broken,
                    count: 0,
                    // Astral and other non-ASCII text, so offsets in code
                    // points, UTF-16 units and bytes differ.
                    text: "Héllo 😀 wörld".to_string(),
                    label: "label A".to_string(),
                    item: rid::FIRST_ITEM,
                    next_id: rid::FIRST_NEW,
                    tick: 0,
                    ticking: None,
                    status: "ready".to_string(),
                    rows: (1..=REF_ROWS).map(|i| format!("row {i}")).collect(),
                    flood: None,
                    round: 0,
                };
                app.tree = app.build();
                app
            }

            /// The tree the app's state makes.
            fn build(&self) -> Mirror {
                let at = |y: i32| {
                    Some(RectI {
                        x: 10,
                        y,
                        w: 120,
                        h: 10,
                    })
                };
                let item = |id: u64, key: &str, role: Role, name: &str, y: i32| Node {
                    key: Some(key.into()),
                    name: name.into(),
                    bounds: at(y),
                    ..Node::new(id, role)
                };
                let children = vec![
                    rid::COUNTER,
                    rid::COUNT,
                    rid::TEXT,
                    rid::SECRET,
                    rid::CUSTOM,
                    rid::LABEL,
                    self.item,
                    rid::TICK,
                    rid::STATUS,
                    rid::LONG,
                    rid::ROWS,
                ];
                let mut nodes = vec![
                    Node {
                        name: "PAP reference".into(),
                        bounds: Some(RectI {
                            x: 0,
                            y: 0,
                            w: WIDTH,
                            h: HEIGHT,
                        }),
                        children,
                        ..Node::new(rid::ROOT, Role::Window)
                    },
                    Node {
                        states: States::ENABLED,
                        actions: vec![1],
                        ..item(rid::COUNTER, "conf.counter", Role::Button, "Count up", 0)
                    },
                    item(
                        rid::COUNT,
                        "conf.count",
                        Role::Label,
                        &format!("count {}", self.count),
                        10,
                    ),
                    Node {
                        states: States::ENABLED,
                        value: Some(NodeValue::Text(self.text.clone())),
                        ..item(rid::TEXT, "conf.text", Role::MultilineTextInput, "Text", 20)
                    },
                    // Its value (REF_SECRET) is the app's alone: never in
                    // the tree.
                    Node {
                        states: States::ENABLED | States::SECURE,
                        ..item(
                            rid::SECRET,
                            "conf.secret",
                            Role::PasswordInput,
                            "Secret",
                            30,
                        )
                    },
                    Node {
                        role_raw: Some("sparkline".into()),
                        ..item(rid::CUSTOM, "conf.custom", Role::Unknown, "Marks", 40)
                    },
                    item(rid::LABEL, "conf.label", Role::Label, &self.label, 50),
                    item(
                        self.item,
                        "conf.item",
                        Role::ListItem,
                        &format!("item {}", self.item),
                        60,
                    ),
                    item(
                        rid::TICK,
                        "conf.tick",
                        Role::Label,
                        &format!("tick {}", self.tick),
                        70,
                    ),
                    item(rid::STATUS, "conf.status", Role::Status, &self.status, 80),
                    Node {
                        value: Some(NodeValue::Text(
                            (0..6000).map(|i| format!("{i:05} ")).collect(),
                        )),
                        ..item(rid::LONG, "conf.long", Role::MultilineTextInput, "Long", 90)
                    },
                    Node {
                        children: (0..REF_ROWS).map(|i| rid::FIRST_ROW + i).collect(),
                        ..item(rid::ROWS, "conf.rows", Role::List, "Rows", 100)
                    },
                ];
                nodes.extend(self.rows.iter().enumerate().map(|(i, name)| Node {
                    name: name.clone(),
                    ..Node::new(rid::FIRST_ROW + i as u64, Role::ListItem)
                }));
                let mut m = Mirror::from_tree(0, rid::ROOT, nodes, None);
                m.set_actions(ref_actions());
                m
            }

            /// Queues one frame after the last one queued.
            fn push(&mut self, body: &Body) {
                let base = self.seq;
                self.seq += 1;
                self.queue
                    .push_back((encode_frame(self.seq, base, body), false));
            }

            /// The app's state changed: a diff, when the consumer can take
            /// one; nothing while nobody observes.
            fn change(&mut self) {
                let next = self.build();
                if self.on && !self.behind {
                    let mut d = diff(&self.tree, &next, &mut self.strings);
                    if self.broken {
                        // Broken on purpose: every upsert resends its role.
                        for up in &mut d.upserts {
                            if let Some(old) = self.tree.node(up.id) {
                                up.role = Some(old.role as i32);
                            }
                        }
                    }
                    if !d.upserts.is_empty() || !d.removed.is_empty() || d.focus.is_some() {
                        self.push(&Body::Diff(d));
                    }
                }
                self.tree = next;
            }

            fn answer(&mut self, request_id: u64, v: &Verdict, result_seq: u64) {
                if !self.on || self.behind {
                    return;
                }
                let (status, message) = match v {
                    Verdict::Done => (pb::InvokeStatus::Done, None),
                    Verdict::Refused(m) => (pb::InvokeStatus::Refused, Some(m.to_string())),
                };
                self.push(&Body::InvokeResult(pb::InvokeResult {
                    request_id,
                    status: status as i32,
                    result_seq,
                    message,
                    ..Default::default()
                }));
            }

            fn invoke(&mut self, payload: &[u8]) {
                let Ok(inv) = pb::Invoke::decode(payload) else {
                    return;
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                // Never started after its deadline (F10).
                if now > inv.deadline_unix_ms && !self.broken {
                    self.answer(inv.request_id, &Verdict::Refused("late"), 0);
                    return;
                }
                let param = |name: &str| {
                    inv.params
                        .iter()
                        .find(|p| p.name == name)
                        .and_then(|p| p.value.clone())
                };
                use pb::param_value::Value as V;
                let before = self.seq;
                let v = match (inv.action, inv.node) {
                    (1, Some(rid::COUNTER)) => {
                        self.count += 1;
                        self.change();
                        Verdict::Done
                    }
                    (100, None) => match (param("text"), param("at")) {
                        (Some(V::Text(t)), Some(V::Number(at))) if at >= 0.0 => {
                            let len = self.text.chars().count();
                            let at = (at as usize).min(len);
                            let byte = self
                                .text
                                .char_indices()
                                .nth(at)
                                .map_or(self.text.len(), |(b, _)| b);
                            // Offsets count code points. Broken on purpose:
                            // UTF-16 units, as a script that forgot astral
                            // characters would (kept within the value).
                            let start = if self.broken {
                                self.text[..byte].encode_utf16().count().min(len)
                            } else {
                                at
                            } as u32;
                            self.text.insert_str(byte, &t);
                            // Typing goes as a text delta, never the value.
                            if self.on && !self.behind {
                                self.push(&Body::TextDelta(pb::TextDelta {
                                    node: rid::TEXT,
                                    start,
                                    delete_len: 0,
                                    insert: t,
                                }));
                            }
                            self.tree = self.build();
                            Verdict::Done
                        }
                        _ => Verdict::Refused("conf.type takes text and at"),
                    },
                    (101, None) => match param("name") {
                        Some(V::Text(n)) => {
                            self.label = n;
                            self.change();
                            Verdict::Done
                        }
                        _ => Verdict::Refused("conf.rename takes name"),
                    },
                    (102, None) => {
                        self.item = self.next_id;
                        self.next_id += 1;
                        self.change();
                        Verdict::Done
                    }
                    (103, None) => match (param("bytes"), param("token")) {
                        (Some(V::Number(b)), Some(V::Text(token))) if b >= 0.0 => {
                            let rounds = (b / FLOOD_ROUND).ceil() as u64;
                            self.flood = Some((rounds.max(1), token));
                            Verdict::Done
                        }
                        _ => Verdict::Refused("conf.flood takes bytes and token"),
                    },
                    (104, None) => match param("on") {
                        Some(V::Flag(on)) => {
                            self.ticking = on.then(std::time::Instant::now);
                            Verdict::Done
                        }
                        _ => Verdict::Refused("conf.tick takes on"),
                    },
                    // Broken on purpose: it says done to what it doesn't know.
                    _ if self.broken => Verdict::Done,
                    _ => Verdict::Refused("unknown verb"),
                };
                let result_seq = if self.seq > before { self.seq } else { 0 };
                self.answer(inv.request_id, &v, result_seq);
            }

            /// What the app does on its own: the tick and a flood's rounds.
            fn work(&mut self) {
                if let Some(t) = self.ticking
                    && t.elapsed() >= Duration::from_millis(200)
                {
                    self.ticking = Some(std::time::Instant::now());
                    self.tick += 1;
                    self.change();
                }
                if let Some((left, token)) = self.flood.take() {
                    let n = left.min(u64::from(FLOOD_ROUNDS_PER_TURN));
                    for _ in 0..n {
                        self.round += 1;
                        let round = self.round;
                        self.rows = (1..=REF_ROWS)
                            .map(|i| format!("row {i} {round:08} {}", "x".repeat(70)))
                            .collect();
                        self.change();
                    }
                    if left > n {
                        self.flood = Some((left - n, token));
                    } else {
                        self.status = format!("flooded {token}");
                        self.change();
                    }
                }
            }

            fn observe(&mut self, on: bool) {
                // Ids hold for the life of the surface. Broken on purpose:
                // observed again, it numbers its item afresh, so the item
                // takes the id the first item had.
                if on && self.broken && self.observed_before {
                    self.item = rid::FIRST_ITEM;
                    self.tree = self.build();
                }
                self.observed_before |= on;
                self.on = on;
                // Observed or not, what is queued is for a consumer that
                // no longer waits for it; observed again, the whole tree.
                self.queue.clear();
                self.behind = true;
            }

            /// Writes what is queued, as far as the ring has room. Returns
            /// whether anything was written.
            fn flush(&mut self) -> bool {
                if self.on && self.behind && self.queue.is_empty() {
                    if self.broken && std::mem::take(&mut self.dropped) {
                        // Broken on purpose: one more diff after a drop,
                        // before the snapshot (it waits for room, as a part).
                        let base = self.seq;
                        self.seq += 1;
                        let stray = encode_frame(self.seq, base, &Body::Diff(pb::Diff::default()));
                        self.queue.push_back((stray, true));
                    }
                    let mut parts = self.tree.to_snapshot(&mut self.strings);
                    if self.broken {
                        // Broken on purpose: the secure field's value.
                        for p in &mut parts {
                            if let Body::Snapshot(s) = p {
                                for n in &mut s.nodes {
                                    if n.id == rid::SECRET {
                                        n.value = Some(pb::Value {
                                            kind: Some(pb::value::Kind::Text(REF_SECRET.into())),
                                        });
                                    }
                                }
                            }
                        }
                    }
                    for f in encode_parts(self.seq + 1, &parts) {
                        self.queue.push_back((f, true));
                    }
                    self.seq += parts.len() as u64;
                    self.behind = false;
                }
                let mut wrote = false;
                while let Some((frame, part)) = self.queue.front() {
                    let seq = pap_schema::Header::decode(frame).map_or(0, |h| h.seq);
                    let outcome = if *part {
                        self.ring.write_part(frame)
                    } else {
                        self.ring.write(frame)
                    };
                    match outcome {
                        WriteOutcome::Written => {
                            self.queue.pop_front();
                            self.written = seq;
                            wrote = true;
                        }
                        // A part waits for room.
                        WriteOutcome::Full => break,
                        // A dropped diff: the ring says resync, and a
                        // snapshot follows once the queue is written.
                        WriteOutcome::Dropped => {
                            self.queue.clear();
                            self.behind = true;
                            self.dropped = true;
                            break;
                        }
                    }
                }
                wrote
            }
        }

        fn ref_actions() -> Vec<Action> {
            let verb = |index: u32, id: &str, label: &str, params: Vec<(&str, ParamKind)>| Action {
                index,
                id: id.into(),
                label: label.into(),
                params: params
                    .into_iter()
                    .map(|(name, kind)| ParamSpec {
                        name: name.into(),
                        kind: kind as i32,
                        choices: Vec::new(),
                    })
                    .collect(),
                risk: Risk::Change,
                undo: UndoKind::None,
                shortcut: None,
            };
            vec![
                Action {
                    risk: Risk::Read,
                    ..verb(1, "press", "Press", Vec::new())
                },
                verb(
                    100,
                    "conf.type",
                    "Type",
                    vec![("text", ParamKind::String), ("at", ParamKind::Number)],
                ),
                verb(
                    101,
                    "conf.rename",
                    "Rename",
                    vec![("name", ParamKind::String)],
                ),
                verb(102, "conf.replace", "Replace the item", Vec::new()),
                verb(
                    103,
                    "conf.flood",
                    "Flood",
                    vec![("bytes", ParamKind::Number), ("token", ParamKind::String)],
                ),
                verb(104, "conf.tick", "Tick", vec![("on", ParamKind::Boolean)]),
            ]
        }

        /// `pap-provider APP_ID reference`: the Rust reference provider, a
        /// window the conformance app checks (`broken`: with some of its
        /// rules broken on purpose, so the checker can be seen to catch
        /// them).
        pub fn reference(app: &str, broken: bool) -> Result<(), String> {
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap {
                keep_invokes: true,
                ..Pap::default()
            };
            let no = |what: &str| format!("no {what}");
            let compositor: WlCompositor = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| no("wl_compositor"))?;
            let shm: WlShm = globals.bind(&qh, 1..=1, ()).map_err(|_| no("wl_shm"))?;
            let wm: XdgWmBase = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| no("xdg_wm_base"))?;
            let provider: PlutosAgentProviderV1 = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| no("plutos_agent_provider_v1"))?;
            let surface = compositor.create_surface(&qh, ());
            let xdg = wm.get_xdg_surface(&surface, &qh, ());
            let top = xdg.get_toplevel(&qh, ());
            top.set_app_id(app.to_string());
            top.set_title("PAP reference".to_string());
            let scene = provider.get_scene(&surface, &qh, ());
            scene.hello("text_delta,snapshot_parts".to_string());
            // A provider takes the ring size from PLUTOS_PAP_RING_BYTES when
            // it is set (Global Constraints).
            let size = std::env::var("PLUTOS_PAP_RING_BYTES")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(DEFAULT_RING_BYTES);
            let (ring, memfd, wake) =
                RingProducer::create(size).map_err(|e| format!("ring: {e}"))?;
            scene.set_ring(memfd.as_fd(), wake.as_fd(), size as u32);
            surface.commit();
            let Some(serial) = await_configure(&mut queue, &mut state)? else {
                return Ok(());
            };
            xdg.ack_configure(serial);
            let buf = buffer(&shm, &qh)?;
            surface.attach(Some(&buf), 0, 0);
            surface.damage_buffer(0, 0, WIDTH, HEIGHT);
            surface.commit();
            if !roundtrip(&mut queue, &mut state)? {
                return Ok(());
            }
            emit("{\"mapped\":true}");

            let mut r = RefApp::new(ring, broken);
            loop {
                if let Some(on) = state.observed.take() {
                    r.observe(on);
                }
                if let Some(serial) = state.configure.take() {
                    xdg.ack_configure(serial);
                }
                for payload in std::mem::take(&mut state.invokes) {
                    r.invoke(&payload);
                }
                r.work();
                // The frames up to the newest written belong to the next
                // surface commit (no picture changes here).
                if r.flush() {
                    scene.commit((r.written >> 32) as u32, r.written as u32);
                    surface.commit();
                }
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// An opaque XRGB8888 buffer of `width` x `height` in one colour.
        fn buffer_coloured(
            shm: &WlShm,
            qh: &QueueHandle<Pap>,
            width: i32,
            height: i32,
            rgb: [u8; 3],
        ) -> Result<WlBuffer, String> {
            let stride = width * 4;
            let len = (stride * height) as usize;
            let mut f = memfd(c"probe-colour", 0)?;
            let px: Vec<u8> = [rgb[2], rgb[1], rgb[0], 0xFF].repeat(len / 4);
            f.write_all(&px).map_err(|e| format!("buffer: {e}"))?;
            let pool = shm.create_pool(f.as_fd(), len as i32, qh, ());
            let buf =
                pool.create_buffer(0, width, height, stride, wl_shm::Format::Xrgb8888, qh, ());
            pool.destroy();
            Ok(buf)
        }

        /// Two WIDTH x HEIGHT buffers in one pool, both `rest` all over, and
        /// the memfd behind them (the second starts `stride * height` in).
        fn buffer_pair(
            shm: &WlShm,
            qh: &QueueHandle<Pap>,
            (width, height): (i32, i32),
            rest: [u8; 3],
        ) -> Result<(File, [WlBuffer; 2]), String> {
            let stride = width * 4;
            let one = (stride * height) as usize;
            let mut f = memfd(c"probe-anim", 0)?;
            let px: Vec<u8> = [rest[2], rest[1], rest[0], 0xFF].repeat(one / 4);
            f.write_all(&px).map_err(|e| format!("buffer: {e}"))?;
            f.write_all(&px).map_err(|e| format!("buffer: {e}"))?;
            let pool = shm.create_pool(f.as_fd(), (2 * one) as i32, qh, ());
            let make = |at: usize| {
                pool.create_buffer(
                    at as i32,
                    width,
                    height,
                    stride,
                    wl_shm::Format::Xrgb8888,
                    qh,
                    (),
                )
            };
            let bufs = [make(0), make(one)];
            pool.destroy();
            Ok((f, bufs))
        }

        fn colour(s: &str) -> Result<[u8; 3], String> {
            let v = u32::from_str_radix(s.trim_start_matches('#'), 16)
                .ok()
                .filter(|_| s.trim_start_matches('#').len() == 6)
                .ok_or_else(|| format!("{s} is not RRGGBB"))?;
            Ok([(v >> 16) as u8, (v >> 8) as u8, v as u8])
        }

        fn size(s: &str) -> Result<(i32, i32), String> {
            let (w, h) = s.split_once('x').ok_or_else(|| format!("{s} is not WxH"))?;
            match (w.parse(), h.parse()) {
                (Ok(w), Ok(h)) if w > 0 && h > 0 => Ok((w, h)),
                _ => Err(format!("{s} is not WxH")),
            }
        }

        /// A mapped xdg surface (made with user data `tag`): the empty
        /// commit, the first configure, the buffer. False on a protocol error.
        fn map_xdg(
            queue: &mut EventQueue<Pap>,
            state: &mut Pap,
            (surface, xdg, tag): (&WlSurface, &XdgSurface, u32),
            buf: &WlBuffer,
            (w, h): (i32, i32),
        ) -> Result<bool, String> {
            state.tagged.remove(&tag);
            surface.commit();
            let serial = loop {
                if !roundtrip(queue, state)? {
                    return Ok(false);
                }
                if let Some(serial) = state.tagged.remove(&tag) {
                    break serial;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            xdg.ack_configure(serial);
            surface.attach(Some(buf), 0, 0);
            surface.damage_buffer(0, 0, w, h);
            surface.commit();
            roundtrip(queue, state)
        }

        /// `pap-popup`: a window of one colour, and on command a popup over
        /// whatever lies there (as a tooltip is) or a second window.
        pub fn popup_app(app: &str, rgb: &str, dims: &str) -> Result<(), String> {
            let rgb = colour(rgb)?;
            let (w, h) = size(dims)?;
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap::default();
            let compositor: WlCompositor = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| "no wl_compositor".to_string())?;
            let shm: WlShm = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| "no wl_shm".to_string())?;
            let wm: XdgWmBase = globals
                .bind(&qh, 1..=3, ())
                .map_err(|_| "no xdg_wm_base".to_string())?;

            let surface = compositor.create_surface(&qh, ());
            let xdg = wm.get_xdg_surface(&surface, &qh, 1u32);
            let top = xdg.get_toplevel(&qh, ());
            top.set_app_id(app.to_string());
            top.set_title("PopupProbe".to_string());
            let buf = buffer_coloured(&shm, &qh, w, h, rgb)?;
            if !map_xdg(&mut queue, &mut state, (&surface, &xdg, 1), &buf, (w, h))? {
                return Ok(());
            }
            emit("{\"mapped\":true}");

            let mut popup: Option<(WlSurface, XdgSurface, XdgPopup)> = None;
            let mut second: Option<(WlSurface, XdgSurface, XdgToplevel)> = None;
            let rx = commands();
            loop {
                while let Ok(cmd) = rx.try_recv() {
                    let words: Vec<&str> = cmd.split_whitespace().collect();
                    match words.as_slice() {
                        ["popup", x, y, pw, ph, c] => {
                            let num = |v: &str| {
                                v.parse::<i32>().map_err(|_| format!("{v} is not a number"))
                            };
                            let (x, y, pw, ph) = (num(x)?, num(y)?, num(pw)?, num(ph)?);
                            let pbuf = buffer_coloured(&shm, &qh, pw, ph, colour(c)?)?;
                            let pos = wm.create_positioner(&qh, ());
                            pos.set_size(pw, ph);
                            pos.set_anchor_rect(x, y, 1, 1);
                            pos.set_anchor(xdg_positioner::Anchor::TopLeft);
                            pos.set_gravity(xdg_positioner::Gravity::BottomRight);
                            let ps = compositor.create_surface(&qh, ());
                            let pxdg = wm.get_xdg_surface(&ps, &qh, 2u32);
                            let pp = pxdg.get_popup(Some(&xdg), &pos, &qh, ());
                            pos.destroy();
                            if !map_xdg(&mut queue, &mut state, (&ps, &pxdg, 2), &pbuf, (pw, ph))? {
                                return Ok(());
                            }
                            popup = Some((ps, pxdg, pp));
                        }
                        ["popdown"] => {
                            if let Some((ps, pxdg, pp)) = popup.take() {
                                pp.destroy();
                                pxdg.destroy();
                                ps.destroy();
                            }
                        }
                        ["window", id, c, d] => {
                            let (sw, sh) = size(d)?;
                            let sbuf = buffer_coloured(&shm, &qh, sw, sh, colour(c)?)?;
                            let ss = compositor.create_surface(&qh, ());
                            let sxdg = wm.get_xdg_surface(&ss, &qh, 3u32);
                            let stop = sxdg.get_toplevel(&qh, ());
                            stop.set_app_id((*id).to_string());
                            stop.set_title("PopupProbeToo".to_string());
                            if !map_xdg(&mut queue, &mut state, (&ss, &sxdg, 3), &sbuf, (sw, sh))? {
                                return Ok(());
                            }
                            second = Some((ss, sxdg, stop));
                        }
                        ["unwindow"] => {
                            if let Some((ss, _, _)) = &second {
                                ss.attach(None, 0, 0);
                                ss.commit();
                            }
                        }
                        _ => {
                            emit(&format!("{{\"unknown\":{}}}", esc(&cmd)));
                            continue;
                        }
                    }
                    if !roundtrip(&mut queue, &mut state)? {
                        return Ok(());
                    }
                    emit(&format!("{{\"done\":{}}}", esc(&cmd)));
                }
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// `pap-anim`: a plain window of WxH (no tree: with `pixels` it is one
        /// canvas, Task 34) whose top PERCENT % changes colour every frame,
        /// about 30 a second, never to a colour it had, and the rest stays
        /// still; 0 is a window that never changes. For the canvas bench (PAP stage 6,
        /// desktop/docker/rig/bench/stage6.sh). Prints `{"mapped":true}`,
        /// then runs until it is stopped.
        pub fn anim_app(app: &str, dims: &str, percent: &str) -> Result<(), String> {
            use std::os::unix::fs::FileExt;
            let (w, h) = size(dims)?;
            let pct: i32 = percent
                .parse()
                .ok()
                .filter(|p| (0..=100).contains(p))
                .ok_or_else(|| format!("{percent} is not a percentage from 0 to 100"))?;
            let band = h * pct / 100;
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap::default();
            let compositor: WlCompositor = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| "no wl_compositor".to_string())?;
            let shm: WlShm = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| "no wl_shm".to_string())?;
            let wm: XdgWmBase = globals
                .bind(&qh, 1..=3, ())
                .map_err(|_| "no xdg_wm_base".to_string())?;
            let surface = compositor.create_surface(&qh, ());
            let xdg = wm.get_xdg_surface(&surface, &qh, 1u32);
            let top = xdg.get_toplevel(&qh, ());
            top.set_app_id(app.to_string());
            top.set_title("AnimProbe".to_string());
            let (file, bufs) = buffer_pair(&shm, &qh, (w, h), [0x20, 0x40, 0x80])?;
            if !map_xdg(
                &mut queue,
                &mut state,
                (&surface, &xdg, 1),
                &bufs[0],
                (w, h),
            )? {
                return Ok(());
            }
            emit("{\"mapped\":true}");
            // Every frame the band gets a colour it never had before (from
            // the frame's number), drawn into the buffer not on screen, so
            // any two pictures of it differ wherever it is.
            let one = (w * 4 * h) as u64;
            let mut band_px = vec![0u8; (w * 4 * band) as usize];
            let mut frame: u32 = 0;
            loop {
                if band > 0 {
                    frame = frame.wrapping_add(1);
                    let back = (frame % 2) as usize;
                    let c = frame.wrapping_mul(2_654_435_761);
                    let px = [(c >> 8) as u8, (c >> 16) as u8, (c >> 24) as u8, 0xFF];
                    for chunk in band_px.chunks_exact_mut(4) {
                        chunk.copy_from_slice(&px);
                    }
                    file.write_all_at(&band_px, back as u64 * one)
                        .map_err(|e| format!("buffer: {e}"))?;
                    surface.attach(Some(&bufs[back]), 0, 0);
                    surface.damage_buffer(0, 0, w, band);
                    surface.commit();
                }
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(if band > 0 { 33 } else { 100 }));
            }
        }

        pub fn flood(n: u32, hold: bool) -> Result<(), String> {
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap::default();
            let compositor: WlCompositor = globals
                .bind(&qh, 1..=4, ())
                .map_err(|_| "no wl_compositor".to_string())?;
            let wm: XdgWmBase = globals
                .bind(&qh, 1..=1, ())
                .map_err(|_| "no xdg_wm_base".to_string())?;
            let provider: PlutosAgentProviderV1 = globals.bind(&qh, 1..=1, ()).map_err(|_| {
                "this compositor does not offer plutos_agent_provider_v1".to_string()
            })?;
            let (_producer, ring, wake) =
                RingProducer::create(DEFAULT_RING_BYTES).map_err(|e| format!("ring: {e}"))?;
            let mut keep = Vec::new();
            for i in 0..n {
                let surface = compositor.create_surface(&qh, ());
                let xdg = wm.get_xdg_surface(&surface, &qh, ());
                let top = xdg.get_toplevel(&qh, ());
                let scene = provider.get_scene(&surface, &qh, ());
                scene.set_ring(ring.as_fd(), wake.as_fd(), DEFAULT_RING_BYTES as u32);
                if !roundtrip(&mut queue, &mut state)? {
                    emit(&format!("{{\"accepted\":{i}}}"));
                    return Ok(());
                }
                keep.push((surface, xdg, top, scene));
            }
            emit(&format!("{{\"rings\":{n}}}"));
            if !hold {
                return Ok(());
            }
            loop {
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }

        pub fn consumer() -> Result<(), String> {
            let conn = Connection::connect_to_env().map_err(|e| format!("cannot connect: {e}"))?;
            let (globals, mut queue) =
                registry_queue_init::<Pap>(&conn).map_err(|e| format!("registry: {e}"))?;
            let qh = queue.handle();
            let mut state = Pap::default();
            let consumer: PlutosAgentConsumerV1 = globals.bind(&qh, 1..=1, ()).map_err(|_| {
                "this compositor does not offer plutos_agent_consumer_v1 (trusted socket only)"
                    .to_string()
            })?;
            if !roundtrip(&mut queue, &mut state)? {
                return Ok(());
            }
            emit("{\"bound\":true}");
            let rx = commands();
            loop {
                while let Ok(cmd) = rx.try_recv() {
                    let (verb, rest) = cmd.split_once(' ').unwrap_or((cmd.as_str(), ""));
                    match verb {
                        "features" => consumer.set_features(rest.to_string()),
                        "follow" => state.follow = Some(rest.to_string()),
                        "subscribe" => state.handles.iter().for_each(|h| consumer.subscribe(h)),
                        "unsubscribe" => state.handles.iter().for_each(|h| consumer.unsubscribe(h)),
                        // Both in one flush, as the helper asks for a fresh
                        // snapshot.
                        "resubscribe" => state.handles.iter().for_each(|h| {
                            consumer.unsubscribe(h);
                            consumer.subscribe(h);
                        }),
                        "invoke" => {
                            let bytes = unhex(rest)?;
                            state
                                .handles
                                .iter()
                                .for_each(|h| consumer.invoke(h, bytes.clone()));
                        }
                        "invoke-n" => {
                            let (n, hex) = rest.split_once(' ').ok_or("invoke-n N HEX")?;
                            let n: usize = n.parse().map_err(|_| "invoke-n N HEX")?;
                            let bytes = unhex(hex)?;
                            for h in &state.handles {
                                for _ in 0..n {
                                    consumer.invoke(h, bytes.clone());
                                }
                            }
                        }
                        "invoke-sync-n" => {
                            let n: u32 = rest.parse().map_err(|_| "invoke-sync-n N")?;
                            for h in &state.handles {
                                for i in 0..n {
                                    consumer.invoke(h, i.to_le_bytes().to_vec());
                                    conn.display().sync(&qh, i);
                                }
                            }
                        }
                        "invoke-bytes" => {
                            let n: usize = rest.parse().map_err(|_| "invoke-bytes N")?;
                            state
                                .handles
                                .iter()
                                .for_each(|h| consumer.invoke(h, vec![0x5a; n]));
                        }
                        _ => {
                            emit(&format!("{{\"unknown\":{}}}", esc(&cmd)));
                            continue;
                        }
                    }
                    if !roundtrip(&mut queue, &mut state)? {
                        return Ok(());
                    }
                    emit(&format!("{{\"done\":{}}}", esc(verb)));
                }
                if !roundtrip(&mut queue, &mut state)? {
                    return Ok(());
                }
                if let Some(key) = &state.follow {
                    state.followed.iter_mut().for_each(|f| f.read(key));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    pub fn run() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let result = match args.first().map(String::as_str) {
            Some("toplevels") => toplevels(),
            Some("activity") => activity(true),
            Some("last") => activity(false),
            Some("vptr-move") => (|| {
                let x = num(args.get(1), "X")?;
                let y = num(args.get(2), "Y")?;
                let w = if args.len() > 3 { num(args.get(3), "W")? } else { 1440 };
                let h = if args.len() > 4 { num(args.get(4), "H")? } else { 900 };
                vptr_move(x, y, w, h)
            })(),
            Some("vptr-hold") => clean_arg(&args[1..]).and_then(vptr_hold),
            Some("vkbd-hold") => (|| {
                let code = num(args.get(1), "KEYCODE")?;
                vkbd_hold(code, clean_arg(&args[2.min(args.len())..])?)
            })(),
            Some("shell-action") | Some("shell-action-stale") | Some("shell-action-not-window") => (|| {
                let app = args.get(1).ok_or("APP_ID is missing")?;
                let action = num(args.get(2), "ACTION")?;
                let target = match args[0].as_str() {
                    "shell-action-stale" => Target::Closed,
                    "shell-action-not-window" => Target::NotAWindow,
                    _ => Target::Live,
                };
                shell_action(app, action, target)
            })(),
            Some("globals") => globals_list(),
            Some("sandbox-socket") => args
                .get(1)
                .ok_or_else(|| "PATH is missing".to_string())
                .and_then(|p| sandbox_socket(p)),
            Some("pap-provider") => args
                .get(1)
                .ok_or_else(|| "APP_ID is missing".to_string())
                .and_then(|a| pap::provider(a, args.get(2).map_or("good", String::as_str))),
            Some("pap-tree-provider") => match args.as_slice() {
                [_, app, title, says] => pap::tree_provider(app, title, says),
                _ => Err("pap-tree-provider needs APP_ID TITLE SAYS".to_string()),
            },
            Some("pap-consumer") => pap::consumer(),
            Some("pap-admin") => pap::admin(),
            Some("pap-layer") => args
                .get(1)
                .ok_or_else(|| "NAMESPACE is missing".to_string())
                .and_then(|n| pap::layer(n, args.get(2).map_or("", String::as_str))),
            Some("pap-shell") => args
                .get(1)
                .ok_or_else(|| "NAMESPACE is missing".to_string())
                .and_then(|n| pap::shell_surface(n)),
            Some("pap-lock") => pap::lock(),
            Some("pap-popup") => match args.as_slice() {
                [_, app, rgb, dims] => pap::popup_app(app, rgb, dims),
                _ => Err("pap-popup needs APP_ID RRGGBB WxH".to_string()),
            },
            Some("pap-anim") => match args.as_slice() {
                [_, app, dims, pct] => pap::anim_app(app, dims, pct),
                _ => Err("pap-anim needs APP_ID WxH PERCENT".to_string()),
            },
            Some("pap-flood") => num(args.get(1), "N")
                .and_then(|n| pap::flood(n, args.get(2).is_some_and(|a| a == "hold"))),
            _ => Err("usage: probe toplevels | activity | last | vptr-move X Y [W H] | vptr-hold [clean MS] | vkbd-hold KEYCODE [clean MS] | shell-action APP_ID ACTION | shell-action-stale APP_ID ACTION | shell-action-not-window APP_ID ACTION | globals | sandbox-socket PATH | pap-provider APP_ID [RING] | pap-tree-provider APP_ID TITLE SAYS | pap-consumer | pap-admin | pap-layer NAMESPACE [again|early-again] | pap-shell NAMESPACE | pap-lock | pap-popup APP_ID RRGGBB WxH | pap-anim APP_ID WxH PERCENT | pap-flood N [hold]".to_string()),
        };
        if let Err(e) = result {
            eprintln!("probe: {e}");
            std::process::exit(1);
        }
    }
}
