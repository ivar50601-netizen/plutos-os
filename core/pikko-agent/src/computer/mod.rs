//! Computer control: typed screen actions, risk rules and hard stops.

pub mod action;
pub mod bench;
mod command_apps;
pub mod consent;
mod field_names;
pub mod helper;
pub mod helper_protocol;
pub mod pap;
mod private_titles;
pub mod redact;
pub mod remote;
pub mod rules;
pub mod service;
pub mod session;
pub mod show_me;
pub mod vision;

pub use action::{
    Button, ComputerAction, Dir, Element, ElementId, Point, Rect, Target, parse_action,
};
pub use helper::{
    BarState, Capture, FakeHelper, HelperError, HelperEvent, InputHelper, Permission,
};
pub use helper_protocol::{Envelope, Request, Response, serve_connection, serve_connection_pap};
pub use redact::{NOTIFICATION_OWNERS, is_notification_owner, must_hide, redact};
pub use remote::{
    ChildLauncher, Launch, Launched, RemoteHelper, helper_launcher, trusted_launcher,
};
pub use rules::{
    NeverShow, Verdict, is_system_prompt_owner, judge, judge_pap, plutos_risk, rule_regex_builds,
};
pub use session::{
    ApprovalCard, Budget, Clock, FakeClock, FakeVisionModel, Limit, Limits, ModelCall, NoBudget,
    Session, SessionDeps, SessionState, StepHold, StepLog, SystemClock, VisionModel,
};
pub use vision::{
    OpenAiVisionModel, SpendBudget, computer_tool_schemas, device_system_prompt,
    device_tool_schemas, pap_tool_schemas, platform_note, system_prompt, teach_tool_schemas,
    text_loop_system_prompt, text_loop_tool_schemas,
};
