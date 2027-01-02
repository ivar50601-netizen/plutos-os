#![cfg(target_os = "linux")]
//! Client bindings for Pikko's Wayland protocols.
//!
//! Linux only (R24): on other systems this crate is empty.

/// The protocols the macros below read. They read them unseen: cargo is told
/// by build.rs, but a compiler cache (sccache, for the packages built on our
/// runners) only knows the files rustc names, and gave back the bindings of an
/// older protocol. Named here, they count as part of this crate's source.
const _: [&[u8]; 4] = [
    include_bytes!("../../../os/pikko-labwc/protocols/pikko-toplevel-info-v1.xml"),
    include_bytes!("../../../os/pikko-labwc/protocols/pikko-input-activity-v1.xml"),
    include_bytes!("../../../os/pikko-labwc/protocols/pikko-shell-control-v1.xml"),
    include_bytes!("../../../os/pikko-labwc/protocols/plutos-agent-v1.xml"),
];

/// `pikko_toplevel_info_v1`: the window list (ids, client-area geometry, pid,
/// stacking, state). Served by pikko-labwc on the trusted socket only.
pub mod toplevel_info {
    /// Client side of the protocol.
    pub mod client {
        use wayland_client;
        #[allow(unused_imports)]
        use wayland_client::protocol::*;

        pub mod __interfaces {
            use wayland_client::backend as wayland_backend;
            wayland_scanner::generate_interfaces!(
                "../../os/pikko-labwc/protocols/pikko-toplevel-info-v1.xml"
            );
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!(
            "../../os/pikko-labwc/protocols/pikko-toplevel-info-v1.xml"
        );
    }
}

/// `pikko_input_activity_v1`: when a person last used a physical device
/// (never the virtual keyboard or pointer). Served by pikko-labwc on the
/// trusted socket only.
pub mod input_activity {
    /// Client side of the protocol.
    pub mod client {
        use wayland_client;
        #[allow(unused_imports)]
        use wayland_client::protocol::*;

        pub mod __interfaces {
            use wayland_client::backend as wayland_backend;
            wayland_scanner::generate_interfaces!(
                "../../os/pikko-labwc/protocols/pikko-input-activity-v1.xml"
            );
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!(
            "../../os/pikko-labwc/protocols/pikko-input-activity-v1.xml"
        );
    }
}

/// `pikko_shell_control_v1`: window actions (snap, thirds, centre, other
/// output). Served by pikko-labwc on the trusted socket only.
pub mod shell_control {
    /// Client side of the protocol.
    pub mod client {
        use wayland_client;
        #[allow(unused_imports)]
        use wayland_client::protocol::*;
        // The window handle the requests name comes from wlr-foreign-toplevel.
        use wayland_protocols_wlr::foreign_toplevel::v1::client::*;

        pub mod __interfaces {
            use wayland_client::backend as wayland_backend;
            use wayland_protocols_wlr::foreign_toplevel::v1::client::__interfaces::*;
            wayland_scanner::generate_interfaces!(
                "../../os/pikko-labwc/protocols/pikko-shell-control-v1.xml"
            );
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!(
            "../../os/pikko-labwc/protocols/pikko-shell-control-v1.xml"
        );
    }
}

/// `plutos_agent_v1`: the Plutos Agent Protocol's control plane. Apps bind the
/// provider (offered on the apps' socket too) and hand over sealed memfd
/// rings; the input helper binds the consumer and the shell the admin (each
/// on the trusted socket, and only that program). All are clients of
/// pikko-labwc.
pub mod plutos_agent {
    /// Client side of the protocol (both the provider and the consumer).
    pub mod client {
        use wayland_client;
        #[allow(unused_imports)]
        use wayland_client::protocol::*;

        pub mod __interfaces {
            use wayland_client::backend as wayland_backend;
            use wayland_client::protocol::__interfaces::*;
            wayland_scanner::generate_interfaces!(
                "../../os/pikko-labwc/protocols/plutos-agent-v1.xml"
            );
        }
        use self::__interfaces::*;

        wayland_scanner::generate_client_code!(
            "../../os/pikko-labwc/protocols/plutos-agent-v1.xml"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::toplevel_info::client::pikko_toplevel_info_v1::Event;

    /// An exhaustive match: adding or removing an event breaks the build here.
    fn name(e: &Event) -> &'static str {
        match e {
            Event::Id { .. } => "id",
            Event::AppId { .. } => "app_id",
            Event::Title { .. } => "title",
            Event::Geometry { .. } => "geometry",
            Event::Pid { .. } => "pid",
            Event::Stacking { .. } => "stacking",
            Event::State { .. } => "state",
            Event::A11y { .. } => "a11y",
            Event::Done => "done",
            Event::Closed => "closed",
        }
    }

    #[test]
    fn generated_client_has_every_event() {
        let all = [
            Event::Id { id: 1 },
            Event::AppId {
                app_id: String::new(),
            },
            Event::Title {
                title: String::new(),
            },
            Event::Geometry {
                output: String::new(),
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            },
            Event::Pid { pid: 0 },
            Event::Stacking { stacking: 0 },
            Event::State { state: 0 },
            Event::A11y {
                bus_name: String::new(),
                object_path: String::new(),
            },
            Event::Done,
            Event::Closed,
        ];
        let names: Vec<&str> = all.iter().map(name).collect();
        assert_eq!(
            names,
            [
                "id", "app_id", "title", "geometry", "pid", "stacking", "state", "a11y", "done",
                "closed"
            ]
        );
    }

    /// An exhaustive match again: adding or removing an event breaks the build here.
    #[test]
    fn activity_events_are_the_ones_the_compositor_sends() {
        use super::input_activity::client::pikko_input_activity_v1::Event as A;
        let all = [
            A::Last {
                time_hi: 0,
                time_lo: 0,
                now_hi: 0,
                now_lo: 0,
            },
            A::HardwareInput {
                kind: 1,
                time_hi: 0,
                time_lo: 0,
            },
        ];
        let names: Vec<&str> = all
            .iter()
            .map(|e| match e {
                A::Last { .. } => "last",
                A::HardwareInput { .. } => "hardware_input",
            })
            .collect();
        assert_eq!(names, ["last", "hardware_input"]);
    }

    /// The action numbers are the protocol's: the shell and the compositor
    /// must agree on them.
    #[test]
    fn shell_control_actions_are_numbered_as_the_protocol_says() {
        use super::shell_control::client::pikko_shell_control_manager_v1::{Action, Error};
        assert_eq!(u32::from(Action::SnapLeft), 1);
        assert_eq!(u32::from(Action::SnapRight), 2);
        assert_eq!(u32::from(Action::ThirdLeft), 3);
        assert_eq!(u32::from(Action::ThirdMiddle), 4);
        assert_eq!(u32::from(Action::ThirdRight), 5);
        assert_eq!(u32::from(Action::Centre), 6);
        assert_eq!(u32::from(Action::NextOutput), 7);
        assert_eq!(u32::from(Action::PreviousOutput), 8);
        assert_eq!(u32::from(Error::InvalidAction), 0);
        assert_eq!(u32::from(Error::UnknownWindow), 1);
    }

    /// The rights bits and error codes are the protocol's: the compositor,
    /// the helper and providers must agree on them.
    #[test]
    fn plutos_agent_numbers_are_the_protocols() {
        use super::plutos_agent::client::{
            plutos_agent_admin_v1::Flags, plutos_agent_consumer_v1::Error as ConsumerError,
            plutos_agent_consumer_v1::InvokeRefusal, plutos_agent_consumer_v1::Rights,
            plutos_agent_provider_v1::Error as ProviderError,
            plutos_agent_scene_v1::Error as SceneError,
        };
        assert_eq!(Rights::See.bits(), 1);
        assert_eq!(Rights::SeeText.bits(), 2);
        assert_eq!(Rights::Act.bits(), 4);
        assert_eq!(Rights::Pixels.bits(), 8);
        assert_eq!(Rights::Teach.bits(), 16);
        assert_eq!(u32::from(ProviderError::SceneExists), 0);
        assert_eq!(u32::from(SceneError::BadRing), 0);
        assert_eq!(u32::from(SceneError::RingAlreadySet), 1);
        assert_eq!(u32::from(SceneError::NotAToplevel), 2);
        assert_eq!(u32::from(SceneError::TooManyScenes), 3);
        assert_eq!(Flags::NeverReadable.bits(), 1);
        assert_eq!(u32::from(InvokeRefusal::NoAct), 0);
        assert_eq!(u32::from(InvokeRefusal::Gone), 1);
        assert_eq!(u32::from(InvokeRefusal::RateLimited), 2);
        assert_eq!(u32::from(InvokeRefusal::Locked), 3);
        assert_eq!(u32::from(ConsumerError::PayloadTooLarge), 0);
    }

    /// An exhaustive match: adding or removing an event breaks the build here.
    #[test]
    fn plutos_agent_scene_events_are_the_ones_the_compositor_sends() {
        use super::plutos_agent::client::plutos_agent_scene_v1::Event as S;
        let all = [
            S::Observed {
                on: 1,
                features: String::new(),
            },
            S::Invoke { payload: vec![] },
            S::TeachAnchor {
                request: 0,
                node_hi: 0,
                node_lo: 0,
            },
            S::Sites {
                chunk: vec![],
                flags: 3,
            },
        ];
        let names: Vec<&str> = all
            .iter()
            .map(|e| match e {
                S::Observed { .. } => "observed",
                S::Invoke { .. } => "invoke",
                S::TeachAnchor { .. } => "teach_anchor",
                S::Sites { .. } => "sites",
            })
            .collect();
        assert_eq!(names, ["observed", "invoke", "teach_anchor", "sites"]);
    }

    /// Version 2 (Task 45h) adds only at the end: the scene's `sites`
    /// event and the admin's `set_sites` request, both since 2, and the
    /// admin's flags for it.
    #[test]
    fn plutos_agent_version_2_adds_the_sites() {
        use super::plutos_agent::client::plutos_agent_admin_v1 as a;
        use super::plutos_agent::client::plutos_agent_scene_v1 as s;
        assert_eq!(s::EVT_SITES_OPCODE, 3);
        assert_eq!(s::EVT_SITES_SINCE, 2);
        assert_eq!(a::REQ_SET_SITES_OPCODE, 3);
        assert_eq!(a::REQ_SET_SITES_SINCE, 2);
        assert_eq!(a::SitesFlags::First.bits(), 1);
        assert_eq!(a::SitesFlags::Last.bits(), 2);
    }

    /// The consumer's events in the protocol's order: the compositor and the
    /// input helper are built from the same file, so an event is only ever
    /// added at the end.
    #[test]
    fn plutos_agent_consumer_events_keep_their_numbers() {
        use super::plutos_agent::client::plutos_agent_consumer_v1 as c;
        assert_eq!(
            [
                c::EVT_SCENE_ADDED_OPCODE,
                c::EVT_SCENE_COMMITTED_OPCODE,
                c::EVT_SCENE_REMOVED_OPCODE,
                c::EVT_SCENE_RIGHTS_OPCODE,
                c::EVT_INVOKE_REFUSED_OPCODE,
                c::EVT_SHELL_SCENE_ADDED_OPCODE,
                c::EVT_SHELL_SCENE_GEOMETRY_OPCODE,
            ],
            [0, 1, 2, 3, 4, 5, 6]
        );
    }
}
