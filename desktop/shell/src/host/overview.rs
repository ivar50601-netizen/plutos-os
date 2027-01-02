//! The overview's side of the host (design 9.2.9, board Overview): the
//! shell-owned spaces, the "Go back in time" strip and their calls. The
//! logic is `pikko_syscore::{spaces, timeline}` and
//! [`crate::services::overview`]; this file wires it to the windows the
//! shell tracks, agentd and the overview page.
//!
//! - Only the overview page reaches these calls. Spaces and windows are
//!   named by the ids the host listed; anything else changes nothing.
//! - Nothing is closed by anything here: a space switch only minimises and
//!   brings windows back.
//! - Sorting runs only on the press of the button. Without agentd's
//!   `local_model` nothing is sent anywhere (windows are grouped by app in
//!   the shell); with it, titles and app names go to that model only.
//! - Putting a change back sends one `Undo { change_id }`, only for a change
//!   the latest timeline listed as undoable, once. A question (putting it
//!   back asks first) is answered on the dock, so the overview closes.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gtk4::glib;
use gtk4::prelude::*;
use pikko_bridge::{
    AgentCard, Call, Event, SpaceTile, SpaceWindow, Surface, TimelineEntry, WindowAction,
};
use pikko_ipc::{Request, Response, WindowBrief};
use pikko_shell_core::agent::AgentDown;
use pikko_shell_core::nevershow::{NeverShowFile, kept_back_in_other, sort_briefs};
use pikko_shell_core::toplevel::ToplevelEvent;
use pikko_syscore::spaces::{SpaceBackend, SpaceId, group_by_app};
use pikko_syscore::timeline;
use serde_json::{Value, json};
use uuid::Uuid;

use super::Host;
use crate::services::overview::{SORT_FAILED_NOTE, Sorted, WlBackend, sort_windows};

const ONLY_IN_OVERVIEW: &str = "That's done in the overview.";
const NOT_LISTED: &str = "That isn't in the overview's list any more. Look again.";
const NOT_A_CHANGE: &str = "That isn't one of the changes listed. Look again.";
const ALREADY_PUTTING_BACK: &str = "That's already being put back.";
const SORTING_NOW: &str = "Sorting is already under way.";
const NOT_FROM_OVERVIEW: &str = "That isn't done from here.";
/// How soon after it closes the overview's view is freed (not inside the
/// page's own call, so its reply still has a page to reach).
const FREE_SOON: Duration = Duration::from_millis(50);

/// What the host keeps for the overview.
#[derive(Default)]
pub struct OverviewState {
    /// The strip as last listed, sent again when only the spaces change.
    timeline: Vec<TimelineEntry>,
    /// The changes the latest list showed as undoable.
    listed: HashSet<Uuid>,
    /// Changes sent to be put back (each once).
    undone: HashSet<Uuid>,
    /// Why the last sort fell back (shown once, until the next sort or
    /// until the overview closes).
    note: Option<String>,
    /// What agentd said it can do, as last read (`local_model`).
    features: Vec<String>,
    /// The spaces were sorted and the sort can be undone.
    sorted: bool,
    /// A sort is under way (one at a time).
    sorting: bool,
}

impl OverviewState {
    fn local_model(&self) -> bool {
        self.features.iter().any(|f| f == "local_model")
    }

    /// Agent mode is on in agentd (it lists the `agent_mode` feature), as last read.
    pub(super) fn agent_mode(&self) -> bool {
        self.features.iter().any(|f| f == "agent_mode")
    }

    /// Keeps what agentd says it can do; true when that changed.
    pub(super) fn set_features(&mut self, features: Vec<String>) -> bool {
        let changed = self.features != features;
        self.features = features;
        changed
    }
}

impl Host {
    /// Super+Tab, or the dock's Overview button: the overview opens on the
    /// screen in use, or closes when it is open.
    pub fn toggle_overview(self: &Rc<Self>) {
        self.toggle_panel(Surface::Overview, None);
    }

    /// A new window joins the current space; a closed one leaves them all.
    /// Only windows the shell was told about are tracked (a window never
    /// reported as new is ignored, as the list of windows does).
    pub(super) fn spaces_track(self: &Rc<Self>, ev: &ToplevelEvent) {
        match ev {
            ToplevelEvent::New(t) => {
                self.spaces
                    .borrow_mut()
                    .on_window(u64::from(t.id), &t.app_id);
            }
            ToplevelEvent::Closed(id) => self.spaces.borrow_mut().on_closed(u64::from(*id)),
            // A new title: only what shows changes.
            ToplevelEvent::Changed(_) => {}
        }
        self.overview_changed();
    }

    /// The overview page is ready (or shows again): it gets everything.
    pub(super) fn overview_opened(self: &Rc<Self>) {
        self.overview.borrow_mut().note = None;
        // At once from what is known, then again with agentd's news.
        self.overview_emit();
        let host = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let _ = host.overview_refresh().await;
        });
    }

    /// The overview closed: its note is forgotten and its view freed soon
    /// (0 at rest).
    pub(super) fn overview_closed(self: &Rc<Self>) {
        {
            let mut st = self.overview.borrow_mut();
            st.note = None;
            st.listed.clear();
        }
        let host = Rc::downgrade(self);
        glib::timeout_add_local_once(FREE_SOON, move || {
            if let Some(host) = host.upgrade() {
                host.free_panel_view(Surface::Overview);
            }
        });
    }

    /// Windows or spaces changed while the overview shows: it is sent again.
    fn overview_changed(self: &Rc<Self>) {
        let showing = self
            .panel_entry(Surface::Overview)
            .is_some_and(|(w, v)| v.is_some() && w.is_visible());
        if showing {
            self.overview_emit();
        }
    }

    /// Closes the overview, if it is open.
    fn close_overview(self: &Rc<Self>) {
        if let Some((w, _)) = self.panel_entry(Surface::Overview) {
            self.hide_panel(&w);
        }
    }

    /// The spaces as the page shows them: icon and title tiles named after
    /// the installed apps, from the shell's own list of windows.
    fn space_tiles(self: &Rc<Self>) -> Vec<SpaceTile> {
        let views = self.window_list("");
        let spaces = self.spaces.borrow();
        let current = spaces.current();
        spaces
            .list()
            .into_iter()
            .map(|s| SpaceTile {
                id: s.id.0,
                name: s.name,
                current: s.id == current,
                windows: s
                    .windows
                    .iter()
                    .filter_map(|w| {
                        let w = u32::try_from(*w).ok()?;
                        views.iter().find(|v| v.id == w).map(|v| SpaceWindow {
                            id: v.id,
                            app: v.app.clone(),
                            title: v.title.clone(),
                        })
                    })
                    .collect(),
            })
            .collect()
    }

    /// Sends the overview what it shows now (no agentd round trip) and
    /// returns it as the reply's data.
    fn overview_emit(self: &Rc<Self>) -> Value {
        let spaces = self.space_tiles();
        let (timeline, note, local_model, can_undo_sort) = {
            let st = self.overview.borrow();
            (
                st.timeline.clone(),
                st.note.clone(),
                st.local_model(),
                st.sorted,
            )
        };
        let data = json!({
            "spaces": spaces,
            "timeline": timeline,
            "note": note,
            "local_model": local_model,
            "can_undo_sort": can_undo_sort,
        });
        self.emit_to(
            Surface::Overview,
            &Event::Overview {
                spaces,
                timeline,
                note,
                local_model,
                can_undo_sort,
            },
        );
        data
    }

    /// Reads agentd's features and today's history, then sends the overview
    /// everything. With agentd down the strip holds only "Now" and the
    /// button groups by app.
    pub(super) async fn overview_refresh(self: &Rc<Self>) -> Result<Value, String> {
        let features = match self.agent_request(Request::Status).await {
            Ok(Response::Status(info)) => info.features,
            _ => Vec::new(),
        };
        let history = match self.agent_request(Request::History).await {
            Ok(Response::History(items)) => items,
            _ => Vec::new(),
        };
        let items = timeline::items(&history, chrono::Local::now());
        {
            let mut st = self.overview.borrow_mut();
            st.features = features;
            st.listed = items
                .iter()
                .filter(|i| i.undoable)
                .filter_map(|i| i.change_id)
                .collect();
            st.timeline = items
                .into_iter()
                .map(|i| TimelineEntry {
                    label: i.label,
                    summary: i.summary,
                    change_id: i.change_id,
                    undoable: i.undoable,
                })
                .collect();
        }
        Ok(self.overview_emit())
    }

    /// The overview's calls, from the overview page only.
    pub(super) async fn overview_call(
        self: &Rc<Self>,
        surface: Surface,
        call: Call,
    ) -> Result<Value, String> {
        if surface != Surface::Overview {
            return Err(ONLY_IN_OVERVIEW.to_owned());
        }
        match call {
            Call::SpacesList | Call::TimelineList => self.overview_refresh().await,
            Call::SpacesGo { id } => self.spaces_go(id),
            Call::SpacesMove { window, to } => self.spaces_move(window, to),
            Call::SpacesRename { id, name } => {
                self.space_known(id)?;
                self.spaces.borrow_mut().rename(SpaceId(id), &name);
                Ok(self.overview_emit())
            }
            Call::SpacesSort => self.spaces_sort().await,
            Call::SpacesUndoSort => {
                if self.spaces.borrow_mut().undo_suggestion() {
                    // Everything of the restored current space is back.
                    let current = self.spaces.borrow().current();
                    self.space_apply(current);
                }
                {
                    let mut st = self.overview.borrow_mut();
                    st.sorted = false;
                    st.note = None;
                }
                Ok(self.overview_emit())
            }
            Call::TimelineRestore { change_id } => self.overview_undo(change_id).await,
            _ => Err(ONLY_IN_OVERVIEW.to_owned()),
        }
    }

    /// An id from the latest list that is a space now.
    fn space_known(&self, id: u32) -> Result<(), String> {
        self.spaces
            .borrow()
            .list()
            .iter()
            .any(|s| s.id.0 == id)
            .then_some(())
            .ok_or_else(|| NOT_LISTED.to_owned())
    }

    /// Makes the compositor show space `id`: its windows back (the last one
    /// raised), the others' minimised.
    fn space_apply(&self, id: SpaceId) {
        let actions = self.spaces.borrow_mut().go(id);
        let backend = WlBackend {
            send: |c: crate::wl::WlCommand| self.window_command(c),
        };
        backend.apply(&actions);
    }

    /// Click or Enter on a space: it is shown and the overview closes.
    fn spaces_go(self: &Rc<Self>, id: u32) -> Result<Value, String> {
        self.space_known(id)?;
        self.space_apply(SpaceId(id));
        self.close_overview();
        Ok(json!(true))
    }

    /// A window pressed in the overview: that window comes up and the
    /// overview closes. Its space is shown first when it isn't the one
    /// showing, as a press on the space does; in the space showing, only
    /// that window comes back, so the others the person minimised stay so.
    pub(super) fn overview_bring(self: &Rc<Self>, window: u32) -> Result<Value, String> {
        let other = {
            let spaces = self.spaces.borrow();
            let current = spaces.current();
            spaces
                .list()
                .into_iter()
                .find(|s| s.windows.contains(&u64::from(window)))
                .map(|s| s.id)
                .filter(|id| *id != current)
        };
        if let Some(id) = other {
            self.space_apply(id);
        }
        self.window_act(window, WindowAction::Activate)?;
        self.close_overview();
        Ok(json!(true))
    }

    /// Drag a tile (or M and a space) to another space. A window that goes
    /// to a space that isn't showing is minimised; one that comes into the
    /// showing space is brought back.
    fn spaces_move(self: &Rc<Self>, window: u32, to: u32) -> Result<Value, String> {
        self.space_known(to)?;
        if self.windows.borrow().get(window).is_none() {
            return Err(NOT_LISTED.to_owned());
        }
        let current = {
            let mut spaces = self.spaces.borrow_mut();
            spaces.move_window(u64::from(window), SpaceId(to));
            spaces.current()
        };
        let cmd = if SpaceId(to) == current {
            crate::wl::WlCommand::Unminimise(window)
        } else {
            crate::wl::WlCommand::Minimise(window)
        };
        self.window_command(cmd);
        Ok(self.overview_emit())
    }

    /// "Group my windows by app" / "Sort my windows into spaces": spaces are
    /// made from the groups. One at a time; nothing moves on screen until
    /// a space is gone to. The note says when a sort fell back.
    async fn spaces_sort(self: &Rc<Self>) -> Result<Value, String> {
        {
            let mut st = self.overview.borrow_mut();
            if st.sorting {
                return Err(SORTING_NOW.to_owned());
            }
            st.sorting = true;
            st.note = None;
        }
        let result = self.sort_now().await;
        self.overview.borrow_mut().sorting = false;
        let sorted = result?;
        // Nothing to group (no windows): the spaces stay as they are.
        let grouped = !sorted.groups.is_empty();
        if grouped {
            self.spaces.borrow_mut().suggest(sorted.groups);
        }
        {
            let mut st = self.overview.borrow_mut();
            st.note = sorted.note;
            st.sorted = st.sorted || grouped;
        }
        Ok(self.overview_emit())
    }

    /// The groups for the windows open now.
    async fn sort_now(self: &Rc<Self>) -> Result<Sorted, String> {
        // Never-show apps are kept back: they go to "Other" and nothing of
        // them is sent (agentd leaves out private windows by title too).
        let views = self.window_list("");
        let (briefs, kept) = {
            let windows = self.windows.borrow();
            sort_briefs(windows.all(), &views, &NeverShowFile::default().current())
        };
        let sorted = self.sort_briefs_now(briefs).await?;
        Ok(Sorted {
            groups: kept_back_in_other(sorted.groups, &kept),
            note: sorted.note,
        })
    }

    /// The groups for `briefs`: agentd's on-device model when it can,
    /// else by app.
    async fn sort_briefs_now(self: &Rc<Self>, briefs: Vec<WindowBrief>) -> Result<Sorted, String> {
        if briefs.is_empty() {
            return Ok(Sorted {
                groups: Vec::new(),
                note: None,
            });
        }
        // What agentd can do now; when it can't be asked, what it could
        // the last time (a model that was there and went away is a
        // fallback with a note, not a silent one).
        if let Ok(Response::Status(info)) = self.agent_request(Request::Status).await {
            self.overview.borrow_mut().features = info.features;
        }
        let features = self.overview.borrow().features.clone();
        let sort_on = match self.agent_request(Request::GetPrefs).await {
            Ok(Response::Prefs(p)) => p.window_sort,
            _ => true,
        };
        let job = self
            .assistant
            .borrow()
            .as_ref()
            .map(|a| (a.client.clone(), a.runtime.handle().clone()));
        let Some((client, runtime)) = job else {
            let note = features
                .iter()
                .any(|f| f == "local_model")
                .then(|| SORT_FAILED_NOTE.to_owned());
            return Ok(Sorted {
                groups: group_by_app(&briefs),
                note,
            });
        };
        let sent = briefs.clone();
        let task =
            runtime.spawn(async move { sort_windows(&client, &sent, sort_on, &features).await });
        Ok(task.await.unwrap_or_else(|_| Sorted {
            groups: group_by_app(&briefs),
            note: Some(SORT_FAILED_NOTE.to_owned()),
        }))
    }

    /// Put back: agentd's undo of `change_id`, only for a change the latest
    /// timeline listed as undoable, once (again only when agentd wasn't
    /// running to answer). agentd's answer (a card) is the reply.
    pub(super) async fn overview_undo(self: &Rc<Self>, change_id: Uuid) -> Result<Value, String> {
        {
            let mut st = self.overview.borrow_mut();
            if !st.listed.contains(&change_id) {
                return Err(NOT_A_CHANGE.to_owned());
            }
            if !st.undone.insert(change_id) {
                return Err(ALREADY_PUTTING_BACK.to_owned());
            }
        }
        let job = self
            .assistant
            .borrow()
            .as_ref()
            .map(|a| a.undo(change_id, false));
        let r = match job {
            Some(job) => job.await,
            None => Err(AgentDown),
        };
        // A question is answered on the dock, where approvals are: it
        // waits in the dock's queue, and the overview gets out of its way.
        let answer = self.dock_agent.borrow_mut().chat(r);
        let asks = answer.queue.is_some();
        if let Some(question) = answer.queue {
            self.card_to_dock(Event::AgentCardQueued(question));
        }
        let card = answer.reply;
        if matches!(card, AgentCard::AssistantOff { .. }) {
            self.overview.borrow_mut().undone.remove(&change_id);
        }
        let _ = self.overview_refresh().await;
        if asks {
            self.close_overview();
        }
        serde_json::to_value(card).map_err(|e| e.to_string())
    }

    /// Agent calls the overview page may not make (the bridge lets it into
    /// the whole agent namespace for Put back and the timeline).
    pub(super) fn overview_agent_refused() -> String {
        NOT_FROM_OVERVIEW.to_owned()
    }
}
