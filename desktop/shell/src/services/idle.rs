//! Idle: screens off, then lock (design 9.1.5), by the policy in
//! `pikko_signin_core::idle::IdleMachine`.
//!
//! The Wayland worker registers `ext_idle_notifier_v1` for
//! [`IdleMachine::screen_off_timeout`] (the battery or the mains timeout,
//! registered again when UPower's `OnBattery` or a setting changes) and
//! reports `Idled`/`Resumed` ([`on_wayland`]). `ScreenOff` turns every
//! output's power off, `ScreenOn` back on, and `Lock` calls
//! [`lockmgr::request_lock`] (a minute after the screens went off, unless
//! the policy says never or the session is locked already). Any input
//! while the screens are off brings them back and cancels the lock.
//!
//! When an alarm or a timer rings ([`ring`]) the screens come on too, but never to an open
//! computer that would have been locked: the lock covers it first. From there they go off at
//! their usual time.
//!
//! Policy: GSettings `idle-screen-off-battery` (300 s), `idle-screen-off-power`
//! (600 s), `idle-lock-after-off` (60 s); 0 means never.
//!
//! Things that keep the screens on and the lock away (`Inhibited(true)`):
//! - a Wayland idle inhibitor: labwc honours it, so the notification never
//!   fires (nothing to do here);
//! - presenting (`HoldReason::Presenting`, [`set_presenting`]);
//! - a logind `idle` inhibitor in block mode, looked at on each idle event
//!   and again every 30 s while the user stays idle;
//! - an `org.freedesktop.ScreenSaver` cookie ([`set_screensaver_inhibited`]).
//!
//! Everything runs on the main loop; no borrow of the state is held over an
//! await.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_signin_core::idle::{IdleAction, IdleInput, IdleMachine, IdlePolicy};

use crate::services::{lockmgr, logind, upower};
use crate::wl::WlCommand;

const SCHEMA: &str = "org.pikkoos.shell";
const KEYS: [&str; 3] = [
    "idle-screen-off-battery",
    "idle-screen-off-power",
    "idle-lock-after-off",
];
/// How often the machine is ticked while the lock is pending.
const TICK: Duration = Duration::from_millis(250);
/// How often a logind `idle` inhibitor is looked for while the user is
/// idle and one blocks.
const RETRY: Duration = Duration::from_secs(30);

struct Idle {
    machine: IdleMachine,
    send: Rc<dyn Fn(WlCommand)>,
    on_battery: bool,
    locked: bool,
    presenting: bool,
    screensaver: bool,
    logind_block: bool,
    /// What the machine was last told about inhibitors.
    inhibited: bool,
    /// The idle notification fired and input hasn't come back.
    wl_idle: bool,
    /// The screens are off.
    off: bool,
    /// The timeout registered with the compositor.
    registered: Option<Option<Duration>>,
    tick_gen: u64,
    retry_gen: u64,
}

thread_local! {
    static IDLE: RefCell<Option<Idle>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Idle) -> R) -> Option<R> {
    IDLE.with_borrow_mut(|i| i.as_mut().map(f))
}

/// `active` or `screen_off` (the test hooks' `State().idle`).
#[cfg_attr(not(feature = "test-hooks"), allow(dead_code))]
pub fn state() -> String {
    let off = with(|i| i.off).unwrap_or(false);
    if off { "screen_off" } else { "active" }.to_owned()
}

/// Starts the idle policy. `send` hands commands to the Wayland worker.
/// Call once, after the worker is running.
pub fn start(send: impl Fn(WlCommand) + 'static) {
    let initial = policy(settings().as_ref());
    let mut idle = Idle {
        machine: IdleMachine::new(initial),
        send: Rc::new(send),
        on_battery: false,
        locked: false,
        presenting: false,
        screensaver: false,
        logind_block: false,
        inhibited: false,
        wl_idle: false,
        off: false,
        registered: None,
        tick_gen: 0,
        retry_gen: 0,
    };
    idle.register();
    IDLE.with_borrow_mut(|i| *i = Some(idle));

    if let Some(s) = settings() {
        s.connect_changed(None, |s, key| {
            if KEYS.contains(&key) {
                let p = policy(Some(s));
                with(|i| i.set_policy(p));
            }
        });
        // Kept alive by its signal handler's own reference.
        std::mem::forget(s);
    }
    glib::MainContext::default().spawn_local(upower::watch_on_battery(|b| {
        with(|i| i.set_on_battery(b)).is_some()
    }));
    glib::MainContext::default().spawn_local(logind::watch_locked(|l| {
        with(|i| i.set_locked(l)).is_some()
    }));
}

fn settings() -> Option<gio::Settings> {
    let source = gio::SettingsSchemaSource::default()?;
    let schema = source.lookup(SCHEMA, true)?;
    KEYS.iter()
        .all(|k| schema.has_key(k))
        .then(|| gio::Settings::new(SCHEMA))
}

/// The policy: the settings, or the defaults without them. Test hooks:
/// `PIKKO_IDLE_TEST=<screen off s>,<lock after off s>` for both power
/// sources.
fn policy(s: Option<&gio::Settings>) -> IdlePolicy {
    #[cfg(feature = "test-hooks")]
    if let Ok(v) = std::env::var("PIKKO_IDLE_TEST")
        && let Some((off, lock)) = v.split_once(',')
        && let (Ok(off), Ok(lock)) = (off.trim().parse::<u64>(), lock.trim().parse::<u64>())
    {
        return IdlePolicy {
            screen_off_battery: Duration::from_secs(off),
            screen_off_power: Duration::from_secs(off),
            lock_after_off: Duration::from_secs(lock),
        };
    }
    let Some(s) = s else {
        return IdlePolicy::default();
    };
    let secs = |k: &str| Duration::from_secs(u64::from(s.uint(k)));
    IdlePolicy {
        screen_off_battery: secs(KEYS[0]),
        screen_off_power: secs(KEYS[1]),
        lock_after_off: secs(KEYS[2]),
    }
}

/// The idle notification fired (`true`) or input came back (`false`).
pub fn on_wayland(idled: bool) {
    if idled {
        let started = with(|i| {
            i.wl_idle = true;
        });
        if started.is_some() {
            check_logind();
        }
    } else {
        with(|i| {
            i.wl_idle = false;
            i.logind_block = false;
            i.retry_gen += 1;
            i.sync_inhibited();
            i.feed(IdleInput::Resumed);
            // A timeout that changed while the screens were off.
            if !i.off {
                i.register();
            }
        });
    }
}

/// The machine woke from sleep (logind `PrepareForSleep(false)`): the
/// screens are switched on whatever this code thought their state was, and
/// the idle state starts over (the compositor's idle notification may have
/// been lost across the sleep).
pub fn resumed() {
    with(|i| {
        i.wl_idle = false;
        i.off = false;
        i.logind_block = false;
        i.retry_gen += 1;
        i.tick_gen += 1;
        (i.send)(WlCommand::ScreenPower(true));
        i.sync_inhibited();
        i.feed(IdleInput::Resumed);
        // Registered again if the timeout changed while the screens were off.
        i.register();
    });
}

/// Something began to ring: dark screens come on.
pub fn ring() {
    with(|i| i.light(IdleInput::Ring));
}

/// Presenting (`HoldReason::Presenting`) came on or went.
pub fn set_presenting(on: bool) {
    with(|i| {
        if i.presenting != on {
            i.presenting = on;
            i.sync_inhibited();
        }
    });
}

/// An `org.freedesktop.ScreenSaver` cookie is held (`true`) or none is.
pub fn set_screensaver_inhibited(on: bool) {
    with(|i| {
        if i.screensaver != on {
            i.screensaver = on;
            i.sync_inhibited();
        }
    });
}

/// Whether something holds idle actions off now: presenting, an
/// `org.freedesktop.ScreenSaver` cookie, or a logind `idle` inhibitor seen
/// on the last look (use [`logind_idle_blocked`] for a fresh one). A Wayland
/// idle inhibitor needs no look: the compositor never fires a watch while
/// one is held.
pub fn inhibited() -> bool {
    with(|i| i.inhibit_wanted()).unwrap_or(false)
}

/// Whether logind has an `idle` inhibitor in block mode.
pub async fn logind_idle_blocked() -> bool {
    logind::inhibitors()
        .await
        .iter()
        .any(|i| i.mode == "block" && i.what.split(':').any(|w| w == "idle"))
}

/// Looks for a logind `idle` inhibitor now, and again every [`RETRY`]
/// while the user stays idle, the screens stay on and one blocks.
fn check_logind() {
    let Some(generation) = with(|i| {
        i.retry_gen += 1;
        i.retry_gen
    }) else {
        return;
    };
    glib::MainContext::default().spawn_local(async move {
        loop {
            let blocked = logind_idle_blocked().await;
            let again = with(|i| {
                if i.retry_gen != generation || !i.wl_idle || i.off {
                    return false;
                }
                i.logind_block = blocked;
                i.sync_inhibited();
                i.try_idle();
                blocked
            })
            .unwrap_or(false);
            if !again {
                break;
            }
            glib::timeout_future(RETRY).await;
        }
    });
}

impl Idle {
    fn inhibit_wanted(&self) -> bool {
        self.presenting || self.screensaver || self.logind_block
    }

    /// Tells the machine when the inhibitors changed. Once nothing
    /// inhibits and the user is idle, the screens go off then.
    fn sync_inhibited(&mut self) {
        let now = self.inhibit_wanted();
        if now == self.inhibited {
            return;
        }
        self.inhibited = now;
        self.feed(IdleInput::Inhibited(now));
        if !now {
            self.try_idle();
        }
    }

    /// The user is idle and nothing inhibits: the screens go off.
    fn try_idle(&mut self) {
        if self.wl_idle && !self.off && !self.inhibited {
            self.feed(IdleInput::ScreenIdle);
        }
    }

    fn feed(&mut self, input: IdleInput) {
        for action in self.machine.step(input, Instant::now()) {
            match action {
                IdleAction::ScreenOff => {
                    self.off = true;
                    (self.send)(WlCommand::ScreenPower(false));
                    self.start_ticks();
                }
                IdleAction::ScreenOn => {
                    self.off = false;
                    self.tick_gen += 1;
                    (self.send)(WlCommand::ScreenPower(true));
                }
                IdleAction::Lock => {
                    self.tick_gen += 1;
                    lockmgr::request_lock();
                }
                IdleAction::CoverFirst => {
                    self.tick_gen += 1;
                    lockmgr::request_lock();
                    self.wait_for_cover();
                }
            }
        }
    }

    /// Says `Covered` as soon as the lock covers the screens, however long it takes to start, or
    /// at once in a session that can't be locked. Until then a key turns them on, as ever.
    fn wait_for_cover(&self) {
        let generation = self.tick_gen;
        let (mut covered, changes) = lockmgr::subscribe_covered();
        glib::MainContext::default().spawn_local(async move {
            if !covered && lockmgr::may_lock().await {
                while !covered {
                    let Ok(now) = changes.recv().await else {
                        return;
                    };
                    covered = now;
                }
            }
            with(|i| {
                if i.tick_gen == generation {
                    i.light(IdleInput::Covered);
                }
            });
        });
    }

    /// Tells the machine something that may turn the screens on without any input. The time until
    /// they go off counts from then: the compositor counts from the last input, and reported that
    /// one already.
    fn light(&mut self, input: IdleInput) {
        let dark = self.off;
        self.feed(input);
        if dark && !self.off {
            self.registered = None;
            self.register();
        }
    }

    /// Ticks the machine until the lock is due (or the screens are back).
    fn start_ticks(&mut self) {
        self.tick_gen += 1;
        let generation = self.tick_gen;
        glib::timeout_add_local(TICK, move || {
            let go = with(|i| {
                if i.tick_gen != generation || !i.off {
                    return false;
                }
                i.feed(IdleInput::Tick);
                i.tick_gen == generation
            })
            .unwrap_or(false);
            if go {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    fn set_locked(&mut self, locked: bool) {
        if self.locked != locked {
            self.locked = locked;
            self.feed(IdleInput::Locked(locked));
        }
    }

    fn set_on_battery(&mut self, on: bool) {
        self.on_battery = on;
        self.feed(IdleInput::OnBattery(on));
        // While the screens are off, the compositor's notification is what
        // reports the key that brings them back: a new one starts out
        // active, so it never would, and the screens would stay dark. The
        // new timeout is registered once input is back ([`on_wayland`]).
        if !self.off {
            self.register();
        }
    }

    /// The policy changed: a new machine with what is known now.
    fn set_policy(&mut self, p: IdlePolicy) {
        self.machine = IdleMachine::new(p);
        self.machine
            .step(IdleInput::OnBattery(self.on_battery), Instant::now());
        self.machine
            .step(IdleInput::Inhibited(self.inhibited), Instant::now());
        self.machine
            .step(IdleInput::Locked(self.locked), Instant::now());
        if self.off {
            self.off = false;
            self.tick_gen += 1;
            (self.send)(WlCommand::ScreenPower(true));
        }
        self.register();
    }

    /// Registers the idle notification for the machine's timeout, when it
    /// isn't the one registered. The compositor's notification is new, so
    /// idleness is reported anew.
    fn register(&mut self) {
        let timeout = self.machine.screen_off_timeout();
        if self.registered == Some(timeout) {
            return;
        }
        self.registered = Some(timeout);
        self.wl_idle = false;
        self.retry_gen += 1;
        (self.send)(WlCommand::IdleTimeout(timeout));
    }
}
