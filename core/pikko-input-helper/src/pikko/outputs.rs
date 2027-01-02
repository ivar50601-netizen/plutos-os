//! Linux: the screens as the compositor lays them out, kept current from
//! `wl_output` and `zxdg_output_v1` events (hotplug included). Everything here
//! runs on the connection thread in `wl.rs`.

use wayland_client::globals::GlobalListContents;
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1::{
    self, ZxdgOutputManagerV1,
};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1::{self, ZxdgOutputV1};

use super::layout::{OutputInfo, Transform};
use super::wl::State;

/// One `wl_output` and what it has told us so far.
pub struct OutputEntry {
    /// The registry name of the global; also the user data of its objects.
    pub global: u32,
    pub wl: WlOutput,
    pub xdg: Option<ZxdgOutputV1>,
    pub name: Option<String>,
    geo_pos: Option<(i32, i32)>,
    mode: Option<(i32, i32)>,
    factor: i32,
    transform: Transform,
    logical_pos: Option<(i32, i32)>,
    logical_size: Option<(i32, i32)>,
}

impl OutputEntry {
    pub fn new(global: u32, wl: WlOutput, xdg: Option<ZxdgOutputV1>) -> Self {
        Self {
            global,
            wl,
            xdg,
            name: None,
            geo_pos: None,
            mode: None,
            factor: 1,
            transform: Transform::Normal,
            logical_pos: None,
            logical_size: None,
        }
    }

    /// The layout entry, once the name and a size are known.
    pub fn info(&self) -> Option<OutputInfo> {
        let name = self.name.as_deref()?;
        let pos = self.logical_pos.or(self.geo_pos).unwrap_or((0, 0));
        OutputInfo::from_wl(
            name,
            pos,
            self.mode,
            self.factor,
            self.transform,
            self.logical_size,
        )
    }

    /// How a copy of this screen is turned against the layout (KB #75).
    pub fn transform(&self) -> Transform {
        self.transform
    }

    /// Gives the objects back to the compositor.
    pub fn release(&self) {
        if let Some(x) = &self.xdg {
            x.destroy();
        }
        if self.wl.version() >= 3 {
            self.wl.release();
        }
    }
}

/// Binds one `wl_output` global (and its logical-layout object).
pub fn bind_output(
    state: &mut State,
    registry: &WlRegistry,
    qh: &QueueHandle<State>,
    name: u32,
    version: u32,
) {
    if state.outputs.iter().any(|o| o.global == name) {
        return;
    }
    let wl: WlOutput = registry.bind(name, version.min(4), qh, name);
    let xdg = state
        .xdg_manager
        .as_ref()
        .map(|m| m.get_xdg_output(&wl, qh, name));
    state.outputs.push(OutputEntry::new(name, wl, xdg));
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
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
            } if interface == "wl_output" => {
                bind_output(state, registry, qh, name, version);
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(i) = state.outputs.iter().position(|o| o.global == name) {
                    state.outputs.remove(i).release();
                    state.output_removed(name);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.iter_mut().find(|o| o.global == *global) else {
            return;
        };
        match event {
            wl_output::Event::Geometry {
                x, y, transform, ..
            } => {
                o.geo_pos = Some((x, y));
                // A transform it doesn't define leaves the last one.
                if let WEnum::Value(t) = transform
                    && let Some(t) = Transform::from_wl(u32::from(t))
                {
                    o.transform = t;
                }
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                if let WEnum::Value(f) = flags
                    && f.contains(wl_output::Mode::Current)
                {
                    o.mode = Some((width, height));
                }
            }
            wl_output::Event::Scale { factor } => o.factor = factor,
            wl_output::Event::Name { name } => o.name = Some(name),
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZxdgOutputManagerV1,
        _: zxdg_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgOutputV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.iter_mut().find(|o| o.global == *global) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.logical_pos = Some((x, y)),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                o.logical_size = Some((width, height))
            }
            zxdg_output_v1::Event::Name { name } => o.name = Some(name),
            _ => {}
        }
    }
}
