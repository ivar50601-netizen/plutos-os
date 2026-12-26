//! The shell's Wayland worker: a second Wayland connection of its own (GTK
//! keeps the first), on its own thread, for the wlroots protocols GTK does
//! not speak. It binds `zwlr_foreign_toplevel_manager_v1` (app windows,
//! [`toplevel`]), `zwlr_gamma_control_manager_v1` (Night light,
//! [`gamma`]), data control (the clipboard history, [`clip`]) and
//! `zwlr_output_manager_v1` (the screens and their layout, [`outputs`]),
//! `ext_idle_notifier_v1` and `zwlr_output_power_manager_v1` (idle and the
//! screens' power, [`idle`]), and pikko-labwc's `plutos_agent_admin_v1` (the
//! apps' rights, and which apps are being read, [`pap`]).
//! Print's screencopy ([`capture`]) opens a short connection of its own
//! for each screenshot.
//!
//! It connects to the display it is given, which must be the compositor's
//! real (trusted) socket: the shell's own `WAYLAND_DISPLAY`, which the
//! session hands it through `trusted.env`. The apps' restricted socket hides
//! foreign-toplevel; there the worker logs that and reports no windows.
//!
//! Events go to the main loop over an `async_channel`; commands come back
//! through [`WorkerHandle::send`], which wakes the thread through a socket
//! pair. The thread ends when the compositor goes away, when the receiver
//! is dropped, or when every handle is dropped; whatever the reason, its
//! last event is [`WlEvent::Disconnected`] (and the channel then closes).
//! The worker does not reconnect: a compositor that goes away ends the
//! session, and restarting the shell with a new one is the session's job
//! (`pikko-shell.service` is part of the graphical session).

pub mod capture;
pub mod clip;
pub mod gamma;
pub mod idle;
pub mod outputs;
pub mod pap;
pub mod toplevel;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use pikko_bridge::WindowAction;
use pikko_shell_core::clip::{ClipId, Item as ClipItem};
use pikko_shell_core::outputs::{Head, Layout};
use rustix::event::{PollFd, PollFlags, poll};
use wayland_client::backend::{ObjectId, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_output, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};

pub use pikko_shell_core::test_state::GammaInfo;
pub use pikko_shell_core::toplevel::{Toplevel, ToplevelEvent, ToplevelId};

/// What the worker reports to the main loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WlEvent {
    Toplevel(ToplevelEvent),
    /// Night light's gamma controls, one per output (after each change).
    Gamma(Vec<GammaInfo>),
    /// The clipboard history, newest first, after each change (and once
    /// when the worker starts watching the selection; never without data
    /// control). The contents are shared with the worker, not copied.
    Clip(Vec<ClipItem>),
    /// The screens connected now (on or off), by connector name, after
    /// each change the compositor reports.
    Heads(Vec<Head>),
    /// The idle notification fired (`true`: no input for the registered
    /// time) or input came back (`false`).
    Idle(bool),
    /// The generic idle watch `id` fired: no input for its registered time.
    Idled {
        id: u32,
    },
    /// Input came back after the generic idle watch `id` had fired.
    Resumed {
        id: u32,
    },
    /// The worker has ended (the compositor went away or the connection
    /// failed). No `Closed` follows for the windows it reported: forget
    /// them all. Commands sent from now on go nowhere.
    Disconnected,
    /// Whether the compositor can place windows (it offers
    /// `pikko_shell_control_v1`: Pikko's labwc on the trusted socket).
    /// Sent once, when the worker has read the compositor's globals.
    CanPlace(bool),
    /// The apps whose trees are being read, as the compositor says
    /// (`plutos_agent_admin_v1.reading`, version 3): once when the admin is
    /// bound, then on every change. Never from an older compositor.
    PapReading(pikko_shell_core::pap_rights::CompositorReading),
}

/// What the main loop asks of the compositor. Ids are [`ToplevelId`]s
/// (`u32`, a per-session counter); an id that is gone is ignored.
// Only the test hooks send commands until the dock does (Task 13).
#[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq)]
pub enum WlCommand {
    Activate(ToplevelId),
    Minimise(ToplevelId),
    Unminimise(ToplevelId),
    Maximise(ToplevelId),
    Unmaximise(ToplevelId),
    Close(ToplevelId),
    /// Night light on every output at `Some(kelvin)`, or off.
    NightLight(Option<u32>),
    /// Pins or unpins a clipboard item (by the history's id).
    ClipPin(ClipId, bool),
    /// Puts a clipboard item back on the clipboard.
    ClipCopy(ClipId),
    /// Puts this text on the clipboard (a snippet).
    CopyText(String),
    /// Sets the screens up so (tested, then applied; nothing when they
    /// already are).
    ApplyLayout(Layout),
    /// Registers the idle notification for this long (`None`: none), in
    /// place of the one registered now.
    IdleTimeout(Option<std::time::Duration>),
    /// Registers (or re-registers) the generic idle watch `id` for
    /// `timeout_ms` of no input; `0` cancels it. Independent of
    /// `IdleTimeout` and of the other ids; answered by `Idled { id }` and
    /// `Resumed { id }`.
    IdleWatch {
        id: u32,
        timeout_ms: u32,
    },
    /// Every output's power: off (`false`) or on.
    ScreenPower(bool),
    /// Places a window (halves, thirds, centre, next screen) through
    /// `pikko_shell_control_v1`. Only the placement actions; ignored when
    /// the compositor has no such global.
    Action(ToplevelId, WindowAction),
    /// One change to the compositor's table of the apps' rights
    /// (`plutos_agent_admin_v1`); dropped when it has none.
    PapRights(pikko_shell_core::pap_rights::AdminOp),
}

/// Sends commands to the worker thread. Cheap to clone.
#[derive(Clone)]
pub struct WorkerHandle {
    commands: mpsc::Sender<WlCommand>,
    /// None when the worker never started.
    wake: Option<Arc<UnixStream>>,
}

impl WorkerHandle {
    /// Queues `cmd` and wakes the worker. Never blocks; a command sent after
    /// the worker ended is dropped.
    pub fn send(&self, cmd: WlCommand) {
        if let Some(wake) = &self.wake
            && self.commands.send(cmd).is_ok()
        {
            // Non-blocking: a full buffer already holds a wake-up.
            let _ = (&**wake).write(&[1]);
        }
    }
}

pub struct Worker;

impl Worker {
    /// Starts the worker on its own thread, connected to `display` (a
    /// socket name in `$XDG_RUNTIME_DIR`, or an absolute path). Pinned
    /// clipboard text is kept at `pins` (`None`: memory only). Failures are
    /// logged; the receiver then just closes.
    pub fn spawn(
        display: &str,
        pins: Option<PathBuf>,
    ) -> (WorkerHandle, async_channel::Receiver<WlEvent>) {
        let (events_tx, events_rx) = async_channel::unbounded();
        let (commands_tx, commands_rx) = mpsc::channel();
        let pair = UnixStream::pair().and_then(|(a, b)| {
            a.set_nonblocking(true)?;
            b.set_nonblocking(true)?;
            Ok((a, b))
        });
        let (wake_tx, wake_rx) = match pair {
            Ok(p) => p,
            Err(e) => {
                eprintln!("pikko-shell: Wayland worker not started: {e}");
                let handle = WorkerHandle {
                    commands: commands_tx,
                    wake: None,
                };
                return (handle, events_rx);
            }
        };
        let display = display.to_owned();
        let started = std::thread::Builder::new()
            .name("pikko-wl".into())
            .spawn(move || {
                if let Err(e) = run(&display, pins, events_tx.clone(), commands_rx, wake_rx) {
                    eprintln!("pikko-shell: Wayland worker stopped: {e}");
                }
                let _ = events_tx.send_blocking(WlEvent::Disconnected);
            });
        // A thread that never started dropped its sender: the receiver
        // closes, which the main loop takes as Disconnected.
        if let Err(e) = started {
            eprintln!("pikko-shell: Wayland worker not started: {e}");
        }
        (
            WorkerHandle {
                commands: commands_tx,
                wake: Some(Arc::new(wake_tx)),
            },
            events_rx,
        )
    }
}

/// Where the socket is: an absolute path as it is, a name in the runtime
/// folder (as libwayland resolves `WAYLAND_DISPLAY`).
pub(crate) fn socket_path(display: &str) -> io::Result<PathBuf> {
    if display.is_empty() {
        return Err(io::Error::other("no Wayland display given"));
    }
    let p = PathBuf::from(display);
    if p.is_absolute() {
        return Ok(p);
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
    Ok(PathBuf::from(runtime).join(p))
}

/// The worker's side of the connection.
pub(crate) struct State {
    events: async_channel::Sender<WlEvent>,
    /// The main loop dropped its receiver: time to stop.
    receiver_gone: bool,
    seat: Option<wl_seat::WlSeat>,
    /// Bound outputs by registry name, and the connector names of every
    /// output bound this session.
    outputs: HashMap<u32, wl_output::WlOutput>,
    output_names: HashMap<ObjectId, String>,
    /// Each output's current mode (width, height, mHz) as wl_output last
    /// said: the size of a custom mode, which output management doesn't
    /// list.
    output_modes: HashMap<ObjectId, (u32, u32, u32)>,
    pub(crate) toplevels: toplevel::Windows,
    pub(crate) gamma: gamma::Gamma,
    pub(crate) clip: clip::Clipboard,
    /// The screens' layout (output management).
    pub(crate) screens: outputs::Outputs,
    /// Idle notification and screen power.
    pub(crate) idle: idle::Idle,
    /// The apps' rights in the compositor.
    pub(crate) pap: pap::Admin,
}

impl State {
    pub(crate) fn emit(&mut self, event: WlEvent) {
        if self.events.send_blocking(event).is_err() {
            self.receiver_gone = true;
        }
    }

    pub(crate) fn output_name(&self, output: &wl_output::WlOutput) -> Option<String> {
        self.output_names.get(&output.id()).cloned()
    }

    /// The current mode of the output named `name`, as wl_output said.
    pub(crate) fn output_size(&self, name: &str) -> Option<(u32, u32, u32)> {
        self.output_names
            .iter()
            .find(|(_, n)| *n == name)
            .and_then(|(id, _)| self.output_modes.get(id).copied())
    }

    fn command(&mut self, cmd: WlCommand) {
        match cmd {
            WlCommand::NightLight(temperature) => gamma::set(self, temperature),
            WlCommand::ClipPin(id, on) => clip::pin(self, id, on),
            WlCommand::ClipCopy(id) => clip::copy_item(self, id),
            WlCommand::CopyText(text) => clip::copy_text(self, text),
            WlCommand::ApplyLayout(layout) => outputs::apply(self, layout),
            WlCommand::IdleTimeout(timeout) => idle::set_timeout(self, timeout),
            WlCommand::IdleWatch { id, timeout_ms } => idle::watch(self, id, timeout_ms),
            WlCommand::ScreenPower(on) => idle::screen_power(self, on),
            WlCommand::PapRights(op) => pap::send(self, op),
            _ => self.toplevels.command(cmd, self.seat.as_ref()),
        }
    }
}

fn wl_err(what: &str, e: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{what}: {e}"))
}

fn run(
    display: &str,
    pins: Option<PathBuf>,
    events: async_channel::Sender<WlEvent>,
    commands: mpsc::Receiver<WlCommand>,
    mut wake: UnixStream,
) -> io::Result<()> {
    let path = socket_path(display)?;
    let stream = UnixStream::connect(&path)
        .map_err(|e| wl_err(&format!("can't connect to {}", path.display()), e))?;
    let conn = Connection::from_socket(stream).map_err(|e| wl_err("no Wayland connection", e))?;
    let (globals, mut queue): (_, EventQueue<State>) =
        registry_queue_init(&conn).map_err(|e| wl_err("can't read the compositor's globals", e))?;
    let qh = queue.handle();

    let mut state = State {
        events,
        receiver_gone: false,
        seat: None,
        outputs: HashMap::new(),
        output_names: HashMap::new(),
        output_modes: HashMap::new(),
        toplevels: toplevel::Windows::default(),
        gamma: gamma::Gamma::default(),
        clip: clip::Clipboard::new(pins),
        screens: outputs::Outputs::default(),
        idle: idle::Idle::default(),
        pap: pap::Admin::default(),
    };
    state.seat = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ()).ok();
    let outputs: Vec<(u32, u32)> = globals.contents().with_list(|list| {
        list.iter()
            .filter(|g| g.interface == wl_output::WlOutput::interface().name)
            .map(|g| (g.name, g.version))
            .collect()
    });
    for (name, version) in outputs {
        bind_output(&mut state, globals.registry(), &qh, name, version);
    }
    // Output names first, so every output_enter below can be named.
    queue
        .roundtrip(&mut state)
        .map_err(|e| wl_err("the compositor did not answer", e))?;
    toplevel::bind(&mut state, &globals, &qh);
    gamma::bind(&mut state, &globals, &qh);
    clip::bind(&mut state, &globals, &qh);
    outputs::bind(&mut state, &globals, &qh);
    toplevel::bind_control(&mut state, &globals, &qh);
    let can_place = state.toplevels.can_place();
    state.emit(WlEvent::CanPlace(can_place));
    idle::bind(&mut state, &globals, &qh);
    // Before any command is read, so the rights sent at start find it.
    pap::bind(&mut state, &globals, &qh);

    loop {
        queue
            .dispatch_pending(&mut state)
            .map_err(|e| wl_err("Wayland dispatch failed", e))?;
        if state.receiver_gone {
            return Ok(());
        }
        // A full socket buffer: wait until it can be written as well.
        let want_write = match conn.flush() {
            Ok(()) => false,
            Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => true,
            Err(e) => return Err(wl_err("the compositor connection ended", e)),
        };
        let Some(guard) = conn.prepare_read() else {
            continue;
        };
        let (wayland_ready, wake_ready, clip_ready) = {
            let wayland_flags = if want_write {
                PollFlags::IN | PollFlags::OUT
            } else {
                PollFlags::IN
            };
            let mut fds = vec![
                PollFd::from_borrowed_fd(guard.connection_fd(), wayland_flags),
                PollFd::new(&wake, PollFlags::IN),
            ];
            // Clipboard reads that finished on their own threads.
            if let Some(fd) = state.clip.wake_fd() {
                fds.push(PollFd::from_borrowed_fd(fd, PollFlags::IN));
            }
            match poll(&mut fds, None) {
                Ok(_) => {}
                Err(rustix::io::Errno::INTR) => continue,
                Err(e) => return Err(e.into()),
            }
            let wl = fds[0].revents();
            (
                wl.intersects(PollFlags::IN | PollFlags::ERR | PollFlags::HUP),
                !fds[1].revents().is_empty(),
                fds.get(2).is_some_and(|f| !f.revents().is_empty()),
            )
        };
        // Writable only: drop the guard; the next turn flushes again.
        if wayland_ready {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(wl_err("the compositor connection ended", e)),
            }
        } else {
            drop(guard);
        }
        if wake_ready && drain(&mut wake) {
            // Every handle is gone: nobody can send commands any more.
            return Ok(());
        }
        while let Ok(cmd) = commands.try_recv() {
            state.command(cmd);
        }
        if clip_ready {
            clip::reads_done(&mut state, &conn);
        }
    }
}

/// Empties the wake socket. True when the worker should stop: end of file
/// (every handle dropped) or a socket error (polling it again would spin).
fn drain(wake: &mut UnixStream) -> bool {
    let mut buf = [0u8; 64];
    loop {
        match wake.read(&mut buf) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return false,
            Err(e) => {
                eprintln!("pikko-shell: Wayland worker wake-up failed: {e}");
                return true;
            }
        }
    }
}

/// Binds a `wl_output` (version 4 for its connector name when offered).
fn bind_output(
    state: &mut State,
    registry: &wl_registry::WlRegistry,
    qh: &QueueHandle<State>,
    name: u32,
    version: u32,
) {
    if state.outputs.contains_key(&name) {
        return;
    }
    let output = registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, ());
    state.outputs.insert(name, output);
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == wl_output::WlOutput::interface().name => {
                bind_output(state, registry, qh, name, version);
                if let Some(output) = state.outputs.get(&name).cloned() {
                    gamma::output_added(state, &output);
                    idle::output_added(state, &output);
                }
            }
            wl_registry::Event::GlobalRemove { name } => {
                // The name stays known: an output_leave for a window on it
                // may still arrive after the output is gone.
                if let Some(output) = state.outputs.remove(&name) {
                    state.output_modes.remove(&output.id());
                    state.toplevels.output_gone(&output.id());
                    gamma::output_gone(state, &output.id());
                    idle::output_gone(state, &output.id());
                    if output.version() >= 3 {
                        output.release();
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        state: &mut Self,
        output: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Name { name } => {
                state.output_names.insert(output.id(), name.clone());
                // Windows that entered it before its name was known.
                for ev in state.toplevels.output_named(&output.id(), &name) {
                    state.emit(WlEvent::Toplevel(ev));
                }
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                refresh,
            } if flags
                .into_result()
                .is_ok_and(|f| f.contains(wl_output::Mode::Current)) =>
            {
                let size = |v: i32| u32::try_from(v).unwrap_or(0);
                state
                    .output_modes
                    .insert(output.id(), (size(width), size(height), size(refresh)));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
