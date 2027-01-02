//! rig-pointer STEP…: a person's hand on the mouse, through the compositor's
//! virtual pointer (zwlr_virtual_pointer_v1). One run is one pointer, so a
//! button can stay down while it moves. For session tests only; never
//! packaged. The layout is 1440×900, as the rig's one screen, unless a
//! `layout` step says otherwise. The steps:
//!
//!   layout W H    the layout is W×H (several screens), from here on
//!   to X Y        go there
//!   glide X Y     go there as a hand does, over a fifth of a second
//!   down | up     press or let go of the left button
//!   click         both
//!   double        two clicks, fast enough to be a double click
//!   right         a click with the right button
//!   wait MS       stay

use std::thread::sleep;
use std::time::Duration;

use wayland_client::protocol::{wl_pointer, wl_registry};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
};

const SCREEN: (u32, u32) = (1440, 900);
/// Linux `BTN_LEFT` and `BTN_RIGHT`.
const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const PAUSE: Duration = Duration::from_millis(50);
const GLIDE: u32 = 20;

type Failed = Box<dyn std::error::Error>;

#[derive(Default)]
struct State {
    manager: Option<ZwlrVirtualPointerManagerV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = event
            && interface == "zwlr_virtual_pointer_manager_v1"
        {
            state.manager = Some(registry.bind(name, 1, qh, ()));
        }
    }
}

wayland_client::delegate_noop!(State: ignore ZwlrVirtualPointerManagerV1);
wayland_client::delegate_noop!(State: ignore ZwlrVirtualPointerV1);

struct Hand {
    pointer: ZwlrVirtualPointerV1,
    queue: EventQueue<State>,
    state: State,
    at: (u32, u32),
    /// The layout's size, for absolute moves.
    layout: (u32, u32),
    /// Every event has a later time (ms) than the one before.
    time: u32,
}

impl Hand {
    fn new() -> Result<Hand, Failed> {
        let conn = Connection::connect_to_env()?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut state = State::default();
        queue.roundtrip(&mut state)?;
        let manager = state
            .manager
            .take()
            .ok_or("the compositor has no virtual pointer")?;
        Ok(Hand {
            pointer: manager.create_virtual_pointer(None, &qh, ()),
            queue,
            state,
            at: (0, 0),
            layout: SCREEN,
            time: 0,
        })
    }

    /// Ends a frame and waits `pause`, which counts as time for the window.
    fn done(&mut self, pause: Duration) -> Result<(), Failed> {
        self.pointer.frame();
        self.queue.roundtrip(&mut self.state)?;
        self.wait(pause);
        Ok(())
    }

    fn wait(&mut self, pause: Duration) {
        sleep(pause);
        self.time += u32::try_from(pause.as_millis()).unwrap_or(u32::MAX / 2);
    }

    fn to(&mut self, x: u32, y: u32, pause: Duration) -> Result<(), Failed> {
        self.pointer
            .motion_absolute(self.time, x, y, self.layout.0, self.layout.1);
        self.at = (x, y);
        self.done(pause)
    }

    fn glide(&mut self, x: u32, y: u32) -> Result<(), Failed> {
        let from = self.at;
        let part = |a: u32, b: u32, i: u32| (a * (GLIDE - i) + b * i) / GLIDE;
        for i in 1..=GLIDE {
            self.to(
                part(from.0, x, i),
                part(from.1, y, i),
                Duration::from_millis(10),
            )?;
        }
        self.wait(PAUSE);
        Ok(())
    }

    fn button(&mut self, button: u32, down: bool) -> Result<(), Failed> {
        let state = if down {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        self.pointer.button(self.time, button, state);
        self.done(PAUSE)
    }

    fn click(&mut self, button: u32) -> Result<(), Failed> {
        self.button(button, true)?;
        self.button(button, false)
    }
}

fn main() -> Result<(), Failed> {
    let mut hand = Hand::new()?;
    let mut steps = std::env::args().skip(1);
    while let Some(step) = steps.next() {
        let mut number = || -> Result<u32, Failed> {
            let word = steps.next().ok_or("a step without its numbers")?;
            Ok(word.parse()?)
        };
        match step.as_str() {
            "layout" => hand.layout = (number()?, number()?),
            "to" => hand.to(number()?, number()?, PAUSE)?,
            "glide" => hand.glide(number()?, number()?)?,
            "down" => hand.button(LEFT, true)?,
            "up" => hand.button(LEFT, false)?,
            "click" => hand.click(LEFT)?,
            "double" => {
                hand.click(LEFT)?;
                hand.click(LEFT)?;
            }
            "right" => hand.click(RIGHT)?,
            "wait" => hand.wait(Duration::from_millis(number()?.into())),
            other => return Err(format!("no step {other:?}").into()),
        }
    }
    hand.pointer.destroy();
    hand.queue.roundtrip(&mut hand.state)?;
    Ok(())
}
