//! The application: one process per app (GApplication id `HostApp::app_id()`,
//! so a second launch reaches the first by D-Bus), the exported actions
//! `hidden(b)` (and Settings' `open-page(s)`), and the command line.
//!
//! `hidden(true)`: each window's web view is destroyed (the web process
//! exits) while the windows keep their size and state; `hidden(false)`: the
//! views come back and the pages get their state. When the last window
//! closes the process exits (only Files holds the application, until what it
//! does in the background is done).

use std::cell::OnceCell;
use std::path::Path;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gio, glib};
use pikko_app_bridge::AppId;
use pikko_app_bridge::roots::Roots;
use pikko_appmenu::client::AppMenuClient;
use pikko_apps_core::appmenu;
use pikko_shell_core::agent::AgentClient;
use pikko_web_host::scheme::{self, Dynamic};
use pikko_web_host::view::ShellViews;

use crate::apps::office::{self, Route};
use crate::backend::{AppBackend, TokenTarget, backend_for};
use crate::cli::{self, Args};
use crate::framework::FrameworkBackend;
use crate::host_app::HostApp;
use crate::window::{AppEnv, Launch};

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

/// The folder of the page `app` shows. Test builds may name another with
/// `PIKKO_APP_TEST_PAGE` (the test app, in place of a page that has no UI yet,
/// or one of its pages, such as `testapp/pap-conformance`).
fn page_of(app: HostApp) -> String {
    #[cfg(feature = "test-hooks")]
    if let Some(p) = std::env::var("PIKKO_APP_TEST_PAGE")
        .ok()
        .filter(|p| test_page_ok(p))
    {
        return p;
    }
    app.command().to_owned()
}

/// A test page's folder: words of lower-case letters, `_` and `-`, joined by
/// `/`.
#[cfg(feature = "test-hooks")]
fn test_page_ok(p: &str) -> bool {
    p.split('/').all(|w| {
        !w.is_empty()
            && w.bytes()
                .all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'-')
    })
}

/// Files and addresses as the OS gave them, as tokens' targets.
fn targets_of(args: &[String], cwd: Option<&Path>) -> Vec<TokenTarget> {
    args.iter()
        .map(|a| {
            let file = match cwd {
                Some(cwd) => gio::File::for_commandline_arg_and_cwd(a, cwd),
                None => gio::File::for_commandline_arg(a),
            };
            match file.path() {
                Some(p) => TokenTarget::Path(p),
                None => TokenTarget::Uri(file.uri().to_string()),
            }
        })
        .collect()
}

/// Publishes this app's menu to the menu bar and hears which item was
/// chosen. The menu is the app's fixed one; an app run where the shell isn't
/// (a bare session) simply has no menu bar to show it.
fn start_menu(app: &gtk4::Application, app_id: HostApp, env: &Rc<AppEnv>) {
    let Some(groups) = appmenu::builtin(app_id.app_id()) else {
        return;
    };
    let client = match AppMenuClient::connect(app_id.app_id()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("pikko-app: no app menu: {e}");
            return;
        }
    };
    let (tx, rx) = async_channel::unbounded::<String>();
    client.on_activate(move |item| {
        let _ = tx.try_send(item);
    });
    if let Err(e) = client.publish(&groups) {
        eprintln!("pikko-app: app menu refused: {e}");
        return;
    }
    let (app, env) = (app.downgrade(), Rc::downgrade(env));
    glib::MainContext::default().spawn_local(async move {
        // The client lives as long as this loop: the process.
        let _client = client;
        while let Ok(item) = rx.recv().await {
            if let (Some(app), Some(env)) = (app.upgrade(), env.upgrade()) {
                env.menu_activate(&app, &item);
            }
        }
    });
}

/// The GApplication id: `HostApp::app_id()`, except that each made app is its
/// own process and so its own id (`org.pikkoos.MadeApp.a-<id>`; the `a-` keeps
/// an id that starts with a digit valid). Its window class stays
/// `org.pikkoos.MadeApp`, which its launcher's StartupWMClass names.
fn application_id(app_id: HostApp, made: Option<&str>) -> String {
    match made {
        Some(id) if app_id == AppId::MadeApp => format!("{}.a-{id}", app_id.app_id()),
        _ => app_id.app_id().to_owned(),
    }
}

pub fn build(app_id: HostApp, made: Option<&str>) -> gtk4::Application {
    if app_id == AppId::MadeApp {
        // The window class every made app shares (GTK takes it from the program name).
        glib::set_prgname(Some(app_id.app_id()));
    }
    let made = made.map(str::to_owned);
    let app = gtk4::Application::builder()
        .application_id(application_id(app_id, made.as_deref()))
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let env: Rc<OnceCell<Rc<AppEnv>>> = Rc::new(OnceCell::new());

    let cell = env.clone();
    app.connect_startup(move |app| {
        // Test builds: laid out as for a right-to-left language.
        #[cfg(feature = "test-hooks")]
        if std::env::var_os("PIKKO_APP_TEST_RTL").is_some() {
            gtk4::Widget::set_default_direction(gtk4::TextDirection::Rtl);
        }
        let views = match ShellViews::new() {
            Ok(v) => v,
            // pikko-web-host has logged why (an inspector variable is set).
            Err(_) => std::process::exit(1),
        };
        // A framework app's own backend answers its calls; the window's is
        // the default one.
        let (backend, framework) = match app_id {
            HostApp::Legacy(app) => (backend_for(app, made.as_deref()), None),
            HostApp::Framework(entry) => (
                Rc::new(FrameworkBackend) as Rc<dyn AppBackend>,
                entry.make.map(|make| make()),
            ),
        };
        let dynamic: Dynamic = backend.dynamic().unwrap_or_else(|| Rc::new(|_| None));
        let policy = backend.clone();
        scheme::register_with_policy(
            views.context(),
            assets::ASSETS,
            dynamic,
            backend.ranged(),
            Rc::new(move |key: &str| policy.csp_for(key)),
        );
        // Canonical, so a home reached through a link still contains the
        // canonical paths Files checks against it.
        let home = glib::home_dir();
        let roots = Roots {
            home: std::fs::canonicalize(&home).unwrap_or(home),
            drives: Vec::new(),
        };
        let agent = AgentClient::from_env()
            .unwrap_or_else(|| AgentClient::in_runtime_dir(&glib::user_runtime_dir()));
        let env = AppEnv::new(
            app_id,
            page_of(app_id),
            backend,
            framework,
            views,
            roots,
            agent,
        );

        let hidden = gio::SimpleAction::new("hidden", Some(glib::VariantTy::BOOLEAN));
        let e = env.clone();
        hidden.connect_activate(move |_, param| {
            if let Some(h) = param.and_then(|p| p.get::<bool>()) {
                e.set_hidden(h);
            }
        });
        app.add_action(&hidden);

        // Settings: switch to a page by id (`pikko-app settings --page <id>`
        // reaches a running instance the same way). Anything that is not a
        // page id changes nothing.
        if app_id == AppId::Settings {
            let open_page = gio::SimpleAction::new("open-page", Some(glib::VariantTy::STRING));
            let e = env.clone();
            open_page.connect_activate(move |_, param| {
                if let Some(page) = param
                    .and_then(|p| p.get::<String>())
                    .and_then(|p| cli::page_of(&p))
                {
                    e.set_hidden(false);
                    e.open_page(page);
                    if let Some(win) = e.windows.borrow().first() {
                        win.window.present();
                    }
                }
            });
            app.add_action(&open_page);
        }

        #[cfg(feature = "test-hooks")]
        if let Some(conn) = app.dbus_connection()
            && let Err(e) = crate::test_hooks::register(&env, &conn)
        {
            eprintln!("pikko-app: test hooks: {e}");
        }
        start_menu(app, app_id, &env);
        env.backend.started(app, &env);
        let _ = cell.set(env);
    });

    app.connect_command_line(move |app, cl| {
        let words: Vec<String> = cl
            .arguments()
            .iter()
            .skip(1)
            .filter_map(|a| a.to_str().map(String::from))
            .collect();
        let args = match Args::parse(&words) {
            Ok(a) if a.app == app_id => a,
            Ok(_) => {
                eprintln!("pikko-app: this process runs another app");
                return 2.into();
            }
            Err(e) => {
                eprintln!("pikko-app: {e}");
                eprintln!("{}", cli::usage());
                return 2.into();
            }
        };
        let Some(env) = env.get() else {
            return 1.into();
        };
        let cwd = cl.cwd();
        let launch = Launch {
            place: args.place,
            page: args.page,
            targets: targets_of(&args.targets, cwd.as_deref()),
            detail: args.detail,
            made: args.made,
            new_kind: args.new_kind,
            app: args.launch,
        };
        // A person who asks for the app again wants to see it.
        env.set_hidden(false);
        let existing = env.windows.borrow().first().cloned();
        if app_id == AppId::Office {
            // One Office window, however it is asked for (Files' double-click,
            // `xdg-open`, an old Docs, Sheets or Slides shortcut): a file or a
            // new file joins it as a tab; nothing asked brings it forward.
            match (office::route(existing.is_some(), &launch), existing) {
                (Route::Forward, Some(win)) => {
                    win.office_forward(&launch);
                    win.window.present();
                }
                (Route::Present, Some(win)) => win.window.present(),
                _ => {
                    env.open_window(app, launch);
                }
            }
            return 0.into();
        }
        if env.backend.launched(&launch.targets) {
            return 0.into();
        }
        match existing {
            // Settings has one window: a second launch brings it up, on the
            // page asked for.
            Some(win) if app_id == AppId::Settings => {
                if let Some(page) = launch.page {
                    env.open_page(page);
                }
                win.window.present();
            }
            // So has a framework app that takes flags (Clock): a second launch
            // with them reaches it (`clock --alarm 7` shows that alarm).
            Some(win) if launch.app.is_some() => {
                if args.flagged
                    && let Some(asked) = launch.app
                {
                    win.launched_again(env, asked);
                }
                win.window.present();
            }
            // Calendar's one window takes the files too.
            Some(win) if app_id == AppId::Calendar => {
                win.open_files(launch.targets);
                win.window.present();
            }
            // One video plays at a time: another file takes its place.
            Some(win) if app_id == AppId::Video => {
                env.backend.relaunch(&launch.targets);
                win.window.present();
            }
            Some(win) if env.backend.takes(&launch.targets, &win.handle()) => {
                win.window.present();
            }
            Some(win)
                if launch.place.is_none()
                    && launch.targets.is_empty()
                    && launch.detail.is_none()
                    && launch.made.is_none() =>
            {
                win.window.present();
            }
            _ => {
                env.open_window(app, launch);
            }
        }
        0.into()
    });
    app
}

#[cfg(all(test, feature = "test-hooks"))]
mod test_page_tests {
    use super::test_page_ok;

    #[test]
    fn test_pages_are_plain_folders() {
        assert!(test_page_ok("testapp"));
        assert!(test_page_ok("testapp/pap-conformance"));
        for bad in [
            "",
            "/testapp",
            "testapp/",
            "testapp//x",
            "../notes",
            "test.app",
            "Testapp",
            "a b",
        ] {
            assert!(!test_page_ok(bad), "{bad}");
        }
    }
}
