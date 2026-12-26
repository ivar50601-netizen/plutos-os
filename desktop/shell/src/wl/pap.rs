//! `plutos_agent_admin_v1`: the shell sets each app's rights in the
//! compositor's table (Task 24). Only pikko-labwc offers it, and only to
//! the shell on the trusted socket; elsewhere the worker says so once and
//! drops what it is asked to send. The table stays in the compositor when
//! the admin goes; the shell sends the whole table each time it starts.
//! Version 2 (Task 45h) also takes Plutos Browser's site list
//! (`set_sites`); an older compositor gets none, and the browser then reads
//! no page. Version 3 says which apps are being read (`reading`, for the
//! looking dot, [`WlEvent::PapReading`]); with an older compositor the dot
//! has agentd's word alone.

use pikko_shell_core::pap_rights::{AdminOp, compositor_reading};
use pikko_wl_protocols::plutos_agent::client::plutos_agent_admin_v1::{
    Event as AdminEvent, PlutosAgentAdminV1,
};
use wayland_client::globals::GlobalList;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

use super::{State, WlEvent};

/// The admin, when the compositor gave it.
#[derive(Default)]
pub struct Admin {
    admin: Option<PlutosAgentAdminV1>,
    /// "Not offered" was said.
    said: bool,
}

pub fn bind(state: &mut State, globals: &GlobalList, qh: &QueueHandle<State>) {
    state.pap.admin = globals.bind::<PlutosAgentAdminV1, _, _>(qh, 1..=3, ()).ok();
}

/// One change to the compositor's table.
pub fn send(state: &mut State, op: AdminOp) {
    let Some(admin) = &state.pap.admin else {
        if !std::mem::replace(&mut state.pap.said, true) {
            eprintln!(
                "pikko-shell: this compositor takes no app rights (plutos_agent_admin_v1); \
                 Plutos's apps are read the old way"
            );
        }
        return;
    };
    match op {
        AdminOp::Set {
            app_id,
            rights,
            flags,
        } => admin.set_rights(app_id, u32::from(rights), flags),
        AdminOp::Clear { app_id } => admin.clear(app_id),
        // The browser's sites need version 2; the list is whole only with
        // its last chunk.
        AdminOp::Sites { app_id, chunks } => {
            if admin.version() < 2 {
                return;
            }
            for (chunk, flags) in chunks {
                admin.set_sites(app_id.clone(), chunk, flags);
            }
        }
    }
}

impl Dispatch<PlutosAgentAdminV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &PlutosAgentAdminV1,
        event: <PlutosAgentAdminV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let AdminEvent::Reading { apps, flags } = event {
            state.emit(WlEvent::PapReading(compositor_reading(&apps, flags)));
        }
    }
}
