//! Test hooks (`--features test-hooks` only, never packaged):
//! `org.pikkoos.GreeterTest1` at `/org/pikkoos/GreeterTest1` on the session
//! bus (the greeter owns `org.pikkoos.Greeter`).
//!
//! - `State() -> s`: the greeter's state as the page gets it, plus
//!   `dom_input_types`, `web_process_count`, `web_process_pids`,
//!   `page_output`, `wallpaper_outputs` and `told_page` (how many times the
//!   page was sent the whole state).
//! - `Call(s) -> s`: one bridge envelope as JSON, made as the greeter page
//!   (same decode, same permissions, same handler); the reply as JSON.
//!
//! Nothing typed into the password field is ever here.

use std::collections::HashMap;
use std::fs;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_bridge::Surface;
use pikko_web_host::view;
use serde_json::{Value, json};

use crate::Greeter;

const PATH: &str = "/org/pikkoos/GreeterTest1";
const INTERFACE: &str = "org.pikkoos.GreeterTest1";

const XML: &str = r#"<node>
  <interface name="org.pikkoos.GreeterTest1">
    <method name="State"><arg name="json" type="s" direction="out"/></method>
    <method name="Call">
      <arg name="envelope" type="s" direction="in"/>
      <arg name="reply" type="s" direction="out"/>
    </method>
  </interface>
</node>"#;

pub fn register(
    g: &Rc<Greeter>,
    conn: &gio::DBusConnection,
) -> Result<gio::RegistrationId, glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let iface = node
        .lookup_interface(INTERFACE)
        .expect("the interface is in XML");
    let g = g.clone();
    conn.register_object(PATH, &iface)
        .method_call(move |_, _, _, _, method, params, invocation| match method {
            "State" => {
                let mut state = serde_json::to_value(g.state()).unwrap_or(Value::Null);
                let (page, walls) = g.outputs();
                if let Some(o) = state.as_object_mut() {
                    o.insert("dom_input_types".into(), json!(g.dom_types()));
                    o.insert("web_process_count".into(), json!(web_process_pids().len()));
                    o.insert("web_process_pids".into(), json!(web_process_pids()));
                    o.insert("page_output".into(), json!(page));
                    o.insert("wallpaper_outputs".into(), json!(walls));
                    o.insert("told_page".into(), json!(g.told()));
                }
                invocation.return_value(Some(&(state.to_string(),).to_variant()));
            }
            "Call" => {
                let (raw,) = params.get::<(String,)>().unwrap_or_default();
                let Some(handler) = g.handler() else {
                    invocation.return_dbus_error(
                        "org.pikkoos.GreeterTest1.NoPage",
                        "the greeter has no page yet",
                    );
                    return;
                };
                glib::MainContext::default().spawn_local(async move {
                    let reply = view::dispatch(Surface::Greeter, &raw, &handler).await;
                    let text = serde_json::to_string(&reply).unwrap_or_default();
                    invocation.return_value(Some(&(text,).to_variant()));
                });
            }
            _ => invocation.return_dbus_error(
                "org.freedesktop.DBus.Error.UnknownMethod",
                &format!("no method {method}"),
            ),
        })
        .build()
}

/// WebKit web processes that descend from this process (the sandbox may put
/// a helper in between).
fn web_process_pids() -> Vec<u32> {
    let me = std::process::id();
    let Ok(dir) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut parent: HashMap<u32, u32> = HashMap::new();
    let mut web = Vec::new();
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
        let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else {
            continue;
        };
        if let Some(ppid) = stat[close + 1..]
            .split_whitespace()
            .nth(1)
            .and_then(|p| p.parse::<u32>().ok())
        {
            parent.insert(pid, ppid);
        }
        if stat[open + 1..close].starts_with("WebKitWebProces") {
            web.push(pid);
        }
    }
    let mut mine = Vec::new();
    for pid in web {
        let mut at = pid;
        for _ in 0..16 {
            match parent.get(&at) {
                Some(&p) if p == me => {
                    mine.push(pid);
                    break;
                }
                Some(&p) if p > 1 => at = p,
                _ => break,
            }
        }
    }
    mine
}
