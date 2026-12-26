//! The apps' rights (Task 24). The shell is the one writer of the
//! compositor's rights table (`plutos_agent_admin_v1`, through the Wayland
//! worker) and of `~/.config/pikko/pap-rights.toml` (F39):
//!
//! - at start, and whenever `pap-rights.toml` or `never-show.toml`
//!   changes, the saved rights, the built-in apps' defaults and the
//!   never-show apps (`never_readable`) go to the compositor;
//! - agentd's `PapGrant` (an app's first-use question answered yes) is
//!   given at once; "Always" is also saved; a session's grants go when its
//!   session ends, or agentd goes;
//! - Settings' changes come as `Shell1.SetRights`, which only the installed
//!   `pikko-app` may call (`dbus_shell`), and are saved, never while a
//!   screen session runs (Task 25: the assistant can't change its own
//!   rights through Settings);
//! - the looking dot's "Stop reading <App>" (Task 25) takes the app's `see`
//!   away for the screen session, in the compositor at once; nothing is
//!   saved.
//! - Sites (Task 44a): agentd's `PapGrant` with a site is kept for the
//!   session ("Always" saves it under `[sites]`), and Settings' `SetRights`
//!   with a site for the id changes it. The compositor's rights table never
//!   holds a site; Plutos Browser is told the sites with `see` (Task 45h,
//!   `RightsTable::sites_for`) through the compositor's `set_sites`, at
//!   start, when a file changes and on every grant and revoke: every one of
//!   those ends in `push`.
//!
//! The logic is `pikko_shell_core::pap_rights`; this is the GTK side.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::gio;
use gtk4::prelude::*;
use pikko_ipc::{Response, SessionPhase};
use pikko_shell_core::agent::AgentSignal;
use pikko_shell_core::nevershow::NeverShowFile;
use pikko_shell_core::pap_rights::{self as rights, AdminOp, Rights, RightsFile, RightsTable};

/// The apps' rights, kept and pushed.
pub struct PapRights {
    path: Option<PathBuf>,
    table: RefCell<RightsTable>,
    never_show: NeverShowFile,
    send: Box<dyn Fn(AdminOp)>,
    monitors: RefCell<Vec<gio::FileMonitor>>,
}

impl PapRights {
    /// Reads the files, sends the whole table through `send`, and watches
    /// the files from then on.
    pub fn start(send: impl Fn(AdminOp) + 'static) -> Rc<PapRights> {
        let path = rights::default_path();
        let never_show = NeverShowFile::default();
        let saved = load(path.as_deref());
        let me = Rc::new(PapRights {
            table: RefCell::new(RightsTable::new(saved, never_show.current())),
            path,
            never_show,
            send: Box::new(send),
            monitors: RefCell::new(Vec::new()),
        });
        me.push();
        me.watch();
        me
    }

    /// Sends what the compositor doesn't hold yet.
    fn push(&self) {
        let ops = self.table.borrow_mut().sync();
        for op in ops {
            (self.send)(op);
        }
    }

    /// The files changed (or may have): read them again.
    fn reload(&self) {
        {
            let mut t = self.table.borrow_mut();
            t.set_saved(load(self.path.as_deref()));
            t.set_never_show(self.never_show.current());
        }
        self.push();
    }

    /// Watches the folder both files are in (a save is a rename into it).
    fn watch(self: &Rc<Self>) {
        let Some(dir) = self.path.as_deref().and_then(|p| p.parent()) else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        let monitor = match gio::File::for_path(dir)
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        {
            Ok(m) => m,
            Err(e) => {
                eprintln!("pikko-shell: the apps' rights aren't watched: {e}");
                return;
            }
        };
        let me = Rc::downgrade(self);
        monitor.connect_changed(move |_, _, _, _| {
            if let Some(me) = me.upgrade() {
                me.reload();
            }
        });
        self.monitors.borrow_mut().push(monitor);
    }

    /// What agentd says: a grant, a session's end, agentd gone.
    pub fn on_agent(&self, s: &AgentSignal) {
        match s {
            AgentSignal::Event(Response::PapGrant {
                app_id,
                rights,
                until,
                site,
            }) => {
                let file = match site {
                    Some(site) => self.table.borrow_mut().grant_site(
                        site,
                        app_id,
                        Rights::from_bits(*rights),
                        *until,
                    ),
                    None => {
                        self.table
                            .borrow_mut()
                            .grant(app_id, Rights::from_bits(*rights), *until)
                    }
                };
                if let Some(file) = file
                    && let Err(e) = self.write(file)
                {
                    eprintln!("pikko-shell: the apps' rights weren't saved: {e}");
                }
            }
            AgentSignal::Event(Response::Session(view)) if ended(view.phase) => {
                self.table.borrow_mut().end_session();
            }
            // A screen session runs: Settings waits until it ends.
            AgentSignal::Event(Response::Session(_)) => {
                self.table.borrow_mut().set_running(true);
                return;
            }
            // agentd is there (again): its grants for this shell are gone,
            // and its status says whether a screen session runs now (the
            // shell may have restarted mid-session), until it says it ended.
            AgentSignal::Up(status) => {
                self.table.borrow_mut().agent_up(status.screen_session);
            }
            // No session outlives agentd.
            AgentSignal::Down | AgentSignal::TooOld => {
                self.table.borrow_mut().end_session();
            }
            _ => return,
        }
        self.push();
    }

    /// Whether a screen session is running (the looking dot stays on, and
    /// Settings can't change the rights).
    pub fn running(&self) -> bool {
        self.table.borrow().running()
    }

    /// Settings' `SetRights`: saved, and given at once. Refused while a
    /// screen session runs ("Stop Plutos first to change this.").
    pub fn set_rights(&self, app_id: &str, bits: u8) -> Result<(), String> {
        // A site's rights come the same way, the site for the id.
        let file = if rights::Site::parse(app_id).is_some() {
            self.table
                .borrow_mut()
                .set_site_rights(app_id, Rights::from_bits(bits))
        } else {
            self.table
                .borrow_mut()
                .set_rights(app_id, Rights::from_bits(bits))
        }
        .map_err(str::to_string)?;
        self.write(file)?;
        self.push();
        Ok(())
    }

    /// The looking dot's "Stop reading <App>": its rights without see (and
    /// see text, act and pixels) until the screen session ends, given to
    /// the compositor at once. True when that changed anything.
    pub fn stop_reading(&self, app_id: &str) -> bool {
        let changed = self.table.borrow_mut().stop_reading(app_id);
        self.push();
        changed
    }

    /// Saves `file` and takes it as the saved rights.
    fn write(&self, file: RightsFile) -> Result<(), String> {
        let path = self
            .path
            .as_deref()
            .ok_or_else(|| "there is no home folder".to_string())?;
        rights::save(path, &file).map_err(|e| e.to_string())?;
        self.table.borrow_mut().set_saved(file);
        Ok(())
    }
}

fn load(path: Option<&std::path::Path>) -> RightsFile {
    match path {
        Some(p) => rights::load(p),
        // No home folder: nothing saved can be read, so nothing counts.
        None => RightsFile {
            damaged: true,
            ..RightsFile::default()
        },
    }
}

/// A session phase after which nothing more is done.
pub fn ended(phase: SessionPhase) -> bool {
    matches!(
        phase,
        SessionPhase::Done
            | SessionPhase::GaveUp
            | SessionPhase::Stopped
            | SessionPhase::LimitReached
    )
}
