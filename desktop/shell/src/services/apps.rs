//! Installed apps, and starting them for the dock and the command bar.
//!
//! An app starts only from its `.desktop` entry, by a desktop id GIO lists
//! and would show ([`launch`] refuses anything else), with the apps'
//! restricted Wayland socket, as a systemd transient service of its own
//! (the entry's `Exec=` words, no shell; see [`start`]) so it and every
//! process it forks outlive the shell and are never in its cgroup. A file is opened the same way, by the app GIO
//! names for its type ([`open_file`]) or one of the apps it lists for it
//! ([`open_file_with`]); GIO hands the app the file, never a shell.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use pikko_shell_core::appmatch::AppEntry;
use pikko_shell_core::appstart::{AppFile, app_env, app_exec_argv, app_unit_name};
use pikko_shell_core::dock::app_scope_name;
use pikko_shell_core::shellctl::utf8_env;

use super::systemd;
use crate::app_unit;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    /// Not an installed app GIO would show.
    NotListed,
    /// No installed app opens this kind of file.
    NoApp,
    /// The session's app socket isn't known (apps never get the shell's).
    NoAppsDisplay,
    /// GIO couldn't start it.
    Failed(String),
}

impl LaunchError {
    /// The words for the page.
    pub fn words(&self) -> &'static str {
        match self {
            LaunchError::NotListed => "That app isn't installed.",
            LaunchError::NoApp => "No installed app opens that file.",
            LaunchError::NoAppsDisplay => "Apps can't be opened right now. Log out and in again.",
            LaunchError::Failed(_) => "That app didn't open. Try again.",
        }
    }
}

/// Every installed app, for naming windows: its desktop id, name and
/// `StartupWMClass` (read from its `.desktop` file).
pub fn installed() -> Vec<AppEntry> {
    let dirs: Vec<PathBuf> = std::iter::once(glib::user_data_dir())
        .chain(glib::system_data_dirs())
        .map(|d| d.join("applications"))
        .collect();
    gio::AppInfo::all()
        .into_iter()
        .filter_map(|a| {
            let id = a.id()?.to_string();
            Some(AppEntry {
                wm_class: wm_class(&dirs, &id),
                name: a.name().to_string(),
                id,
            })
        })
        .collect()
}

/// The desktop ids the dock may start: installed entries GIO would show.
pub fn launchable() -> Vec<String> {
    shown()
        .filter_map(|a| a.id().map(|s| s.to_string()))
        .collect()
}

/// `[{desktop_id, name}]` of every launchable app, by name.
pub fn list() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = shown()
        .filter_map(|a| Some((a.id()?.to_string(), a.name().to_string())))
        .collect();
    v.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    v
}

/// The name of the installed app `desktop_id` (with `.desktop`) if the shell
/// would launch it.
pub fn name_of(desktop_id: &str) -> Option<String> {
    shown()
        .find(|a| a.id().is_some_and(|id| id == desktop_id))
        .map(|a| a.name().to_string())
}

fn shown() -> impl Iterator<Item = gio::AppInfo> {
    gio::AppInfo::all().into_iter().filter(|a| a.should_show())
}

/// Starts the app `desktop_id` (see the module notes).
pub async fn launch(desktop_id: &str) -> Result<(), LaunchError> {
    let app = shown()
        .find(|a| a.id().is_some_and(|id| id == desktop_id))
        .ok_or(LaunchError::NotListed)?;
    start(&app, desktop_id, &[], Entry::Itself).await
}

/// Clock's desktop id.
pub const CLOCK_APP: &str = "org.pikkoos.Clock.desktop";

/// Opens Clock, and in it the alarm with this number (`pikko-app clock
/// --alarm 3`). Nothing but a number is ever added to an entry's words.
pub async fn open_clock(alarm: Option<u32>) -> Result<(), LaunchError> {
    let app = shown()
        .find(|a| a.id().is_some_and(|id| id == CLOCK_APP))
        .ok_or(LaunchError::NotListed)?;
    let entry = alarm.map_or(Entry::Itself, Entry::Alarm);
    start(&app, CLOCK_APP, &[], entry).await
}

/// The one desktop action the shell starts (the Bin, which lives in Files).
const BIN_APP: &str = "org.pikkoos.Files.desktop";
const BIN_ACTION: &str = "Bin";

/// Starts the desktop action `action` of the app `desktop_id` (the entry's
/// `[Desktop Action ...]` group, `Exec=` words and no shell). Only Files'
/// **Bin** action (`pikko-app files --place bin`) is accepted; any other
/// pair is refused.
pub async fn launch_action(desktop_id: &str, action: &str) -> Result<(), LaunchError> {
    if desktop_id != BIN_APP || action != BIN_ACTION {
        return Err(LaunchError::NotListed);
    }
    let app = shown()
        .find(|a| a.id().is_some_and(|id| id == desktop_id))
        .ok_or(LaunchError::NotListed)?;
    start(&app, desktop_id, &[], Entry::Action(action)).await
}

/// The content type GIO gives `path` by its name alone (a folder is
/// `inode/directory`): the file is never read to guess it.
fn content_type(path: &Path) -> String {
    if path.is_dir() {
        return "inode/directory".to_owned();
    }
    gio::content_type_guess(Some(path), None::<&[u8]>)
        .0
        .to_string()
}

/// The apps that open `path`'s type, as `(desktop id, name)`: the default
/// one first, then the others GIO lists, only ones it would show; at most
/// `max`.
pub fn handlers(path: &Path, max: usize) -> Vec<(String, String)> {
    let ct = content_type(path);
    let default = gio::AppInfo::default_for_type(&ct, false);
    let mut out: Vec<(String, String)> = Vec::new();
    for app in default.into_iter().chain(gio::AppInfo::all_for_type(&ct)) {
        if out.len() >= max {
            break;
        }
        let Some(id) = app.id().map(|s| s.to_string()) else {
            continue;
        };
        if app.should_show() && !out.iter().any(|(i, _)| *i == id) {
            out.push((id, app.name().to_string()));
        }
    }
    out
}

/// The desktop id of the app [`open_file`] opens `path` in.
pub fn opener_of(path: &Path) -> Option<String> {
    gio::AppInfo::default_for_type(&content_type(path), false)?
        .id()
        .map(|s| s.to_string())
}

/// Opens `path` in the app GIO names for its type (see the module notes).
pub async fn open_file(path: &Path) -> Result<(), LaunchError> {
    let ct = content_type(path);
    let app = gio::AppInfo::default_for_type(&ct, false).ok_or(LaunchError::NoApp)?;
    let id = app.id().map(|s| s.to_string()).ok_or(LaunchError::NoApp)?;
    start(&app, &id, &[gio::File::for_path(path)], Entry::Itself).await
}

/// Opens `path` in the app `desktop_id`, one of [`handlers`]'s for it.
pub async fn open_file_with(path: &Path, desktop_id: &str) -> Result<(), LaunchError> {
    let ct = content_type(path);
    let app = gio::AppInfo::all_for_type(&ct)
        .into_iter()
        .chain(gio::AppInfo::default_for_type(&ct, false))
        .filter(|a| a.should_show())
        .find(|a| a.id().is_some_and(|id| id == desktop_id))
        .ok_or(LaunchError::NotListed)?;
    start(
        &app,
        desktop_id,
        &[gio::File::for_path(path)],
        Entry::Itself,
    )
    .await
}

/// What of a `.desktop` file is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry<'a> {
    Itself,
    /// Its `[Desktop Action ...]` group of this name.
    Action(&'a str),
    /// Clock, with `--alarm` and this number.
    Alarm(u32),
}

/// Starts `app` (desktop id `desktop_id`) with `files`, on the apps'
/// socket. An ordinary entry runs as a transient service of its own
/// ([`crate::app_unit`]): systemd starts it, so a child it forks at once
/// is never in the shell's cgroup. GIO starts it instead when the bus
/// does (D-Bus activation: its own unit), when it runs in a terminal, when
/// its `Exec=` can't be read here, or when systemd won't start it; then
/// each process GIO reports goes into a scope of its own, as before.
async fn start(
    app: &gio::AppInfo,
    desktop_id: &str,
    files: &[gio::File],
    entry: Entry<'_>,
) -> Result<(), LaunchError> {
    let display = systemd::apps_wayland_display()
        .await
        .ok_or(LaunchError::NoAppsDisplay)?;
    let ctx: gio::AppLaunchContext = match gdk::Display::default() {
        Some(d) => d.app_launch_context().upcast(),
        None => gio::AppLaunchContext::new(),
    };
    ctx.setenv("WAYLAND_DISPLAY", &display);
    if let Some(service) = Service::of(app, files, entry) {
        let token = ctx.startup_notify_id(Some(app), files);
        let env = app_env(&utf8_env(std::env::vars_os()), &display, token.as_deref());
        if let Some(program) = app_unit::program_path(&service.argv[0], &env) {
            let unit = app_unit_name(desktop_id, glib::random_int());
            match app_unit::start_service(
                &unit,
                desktop_id,
                &program,
                &service.argv,
                &env,
                service.cwd.as_deref(),
            )
            .await
            {
                Ok(()) => return Ok(()),
                Err(e) => {
                    eprintln!("pikko-shell: systemd didn't start {desktop_id} ({e}); GIO starts it")
                }
            }
        }
        if let Some(t) = token {
            ctx.launch_failed(&t);
        }
    }
    // GIO reports each process it starts (none for a D-Bus activated app,
    // which the bus starts in its own unit).
    let pids: Rc<RefCell<Vec<u32>>> = Rc::default();
    let seen = pids.clone();
    let handler = ctx.connect_launched(move |_, _, data| {
        let pid = glib::VariantDict::new(Some(data))
            .lookup::<i32>("pid")
            .ok()
            .flatten()
            .and_then(|p| u32::try_from(p).ok())
            .filter(|p| *p > 0);
        if let Some(pid) = pid {
            seen.borrow_mut().push(pid);
        }
    });
    // An action has no GIO fallback here (GIO's action launch is Unix-only
    // API this crate doesn't link), and GIO adds no words of ours: these run
    // by systemd or not at all.
    if entry != Entry::Itself {
        ctx.disconnect(handler);
        return Err(LaunchError::Failed(format!(
            "{desktop_id}: {entry:?} not started"
        )));
    }
    let launched = app.launch(files, Some(&ctx));
    ctx.disconnect(handler);
    launched.map_err(|e| LaunchError::Failed(e.to_string()))?;
    let pids = pids.take();
    for pid in pids {
        let unit = app_scope_name(desktop_id, glib::random_int());
        if let Err(e) = systemd::scope_app(&unit, pid, desktop_id).await {
            // The app runs; it just shares the shell's cgroup.
            eprintln!("pikko-shell: no scope for {desktop_id}: {e}");
        }
    }
    Ok(())
}

/// How systemd runs an ordinary entry: its `Exec=` words with the field
/// codes filled, and its `Path=`.
struct Service {
    argv: Vec<String>,
    cwd: Option<String>,
}

impl Service {
    /// `None` for an entry the bus starts (`DBusActivatable=true`), one
    /// that runs in a terminal (`Terminal=true`), or one whose `Exec=`
    /// isn't understood here ([`app_exec_argv`]).
    fn of(app: &gio::AppInfo, files: &[gio::File], entry: Entry<'_>) -> Option<Service> {
        let file = app
            .find_property("filename")
            .and_then(|_| app.property::<Option<String>>("filename"))?;
        let kf = glib::KeyFile::new();
        kf.load_from_file(&file, glib::KeyFileFlags::NONE).ok()?;
        let flag = |k: &str| kf.boolean("Desktop Entry", k).unwrap_or(false);
        if flag("DBusActivatable") || flag("Terminal") {
            return None;
        }
        // An action runs its own group's `Exec=`; the entry's otherwise.
        let command = match entry {
            Entry::Action(a) => kf
                .string(&format!("Desktop Action {a}"), "Exec")
                .ok()?
                .to_string(),
            Entry::Itself | Entry::Alarm(_) => app
                .commandline()
                .and_then(|c| c.to_str().map(str::to_owned))?,
        };
        let words: Vec<String> = glib::shell_parse_argv(command)
            .ok()?
            .iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        let files: Vec<AppFile> = files
            .iter()
            .map(|f| {
                Some(AppFile {
                    path: f.path()?.to_str()?.to_owned(),
                    uri: f.uri().to_string(),
                })
            })
            .collect::<Option<_>>()?;
        let mut argv = app_exec_argv(&words, &files)?;
        if let Entry::Alarm(id) = entry {
            argv.extend(["--alarm".to_owned(), id.to_string()]);
        }
        let cwd = kf
            .string("Desktop Entry", "Path")
            .ok()
            .map(|s| s.to_string())
            .filter(|p| p.starts_with('/'));
        Some(Service { argv, cwd })
    }
}

/// `StartupWMClass=` of the desktop file `id`, looked up the way desktop ids
/// map to files (`a-b.desktop` may be `a/b.desktop`), first match wins.
fn wm_class(dirs: &[PathBuf], id: &str) -> Option<String> {
    let mut names = vec![PathBuf::from(id)];
    let parts: Vec<&str> = id.split('-').collect();
    for i in 1..parts.len() {
        names.push(PathBuf::from(parts[..i].join("/")).join(parts[i..].join("-")));
    }
    for dir in dirs {
        for name in &names {
            let path = dir.join(name);
            if !path.is_file() {
                continue;
            }
            let kf = glib::KeyFile::new();
            if kf.load_from_file(&path, glib::KeyFileFlags::NONE).is_err() {
                return None;
            }
            return kf
                .string("Desktop Entry", "StartupWMClass")
                .ok()
                .map(|s| s.to_string());
        }
    }
    None
}
