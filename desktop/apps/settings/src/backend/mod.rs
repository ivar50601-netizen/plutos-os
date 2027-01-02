//! The page backends: one module per Settings page group, each answering its
//! own namespace's calls. Task 10 adds the typed preferences ([`prefs`]).

pub mod about;
pub mod access;
pub mod accounts;
pub mod ai;
pub mod appearance;
pub mod apps;
pub mod bluetooth;
pub mod connectors;
pub mod developers;
pub mod displays;
pub mod input;
pub mod language;
pub mod net;
pub mod net_sys;
pub mod notifications;
pub mod pap;
pub mod phone;
pub mod power;
pub mod power_sys;
pub mod prefs;
pub mod print;
pub mod security;
pub mod sound;
pub mod sound_sys;
pub mod storage;
pub mod time;
pub mod update_channel;
pub mod updates;

/// Where a backend's events go: the window's page. The host implements this
/// over its tagged emit (the tag is a short, non-secret label that the test
/// log keeps beside the event's name; here, a setting's GSettings key name).
/// The payload is never logged.
pub trait EventSink {
    fn emit(&self, tag: &str, json: &str);
}
