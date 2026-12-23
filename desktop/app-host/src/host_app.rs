//! The app one `pikko-app` process runs: one of the built-in apps the host
//! knows by name (`AppId`, whose calls the bridge decodes), or one in its own
//! folder (`desktop/apps/<name>`), which the generated registry describes and
//! whose backend decodes its own calls.

use pikko_app_bridge::AppId;
use plutos_app::registry::Entry;

use crate::cli;

#[derive(Clone, Copy, Debug)]
pub enum HostApp {
    /// A built-in app on the old central path.
    Legacy(AppId),
    /// An app in its own folder, from `pikko_apps_registry::APPS`.
    Framework(&'static Entry),
}

/// Two apps are the same app when their ids are.
impl PartialEq for HostApp {
    fn eq(&self, other: &HostApp) -> bool {
        self.app_id() == other.app_id()
    }
}

impl Eq for HostApp {}

impl PartialEq<AppId> for HostApp {
    fn eq(&self, other: &AppId) -> bool {
        self.legacy() == Some(*other)
    }
}

impl From<AppId> for HostApp {
    fn from(app: AppId) -> HostApp {
        HostApp::Legacy(app)
    }
}

impl HostApp {
    /// The id on the bus and in the `.desktop` file.
    pub fn app_id(&self) -> &'static str {
        match self {
            HostApp::Legacy(app) => app.app_id(),
            HostApp::Framework(entry) => entry.id,
        }
    }

    /// The command-line word, which is also the folder of its page
    /// (`pikko://app/<command>/`).
    pub fn command(&self) -> &'static str {
        match self {
            HostApp::Legacy(app) => cli::app_name(*app),
            HostApp::Framework(entry) => entry.command,
        }
    }

    /// The window's title until the page sets one.
    pub fn title(&self) -> &'static str {
        match self {
            HostApp::Legacy(app) => legacy_title(*app),
            HostApp::Framework(entry) => entry.name,
        }
    }

    /// The window's first size.
    pub fn default_size(&self) -> (i32, i32) {
        match self {
            HostApp::Legacy(app) => legacy_size(*app),
            HostApp::Framework(entry) => (entry.width, entry.height),
        }
    }

    /// The built-in app, when it is on the old path.
    pub fn legacy(&self) -> Option<AppId> {
        match self {
            HostApp::Legacy(app) => Some(*app),
            HostApp::Framework(_) => None,
        }
    }

    /// The name its PAP tree goes by: the `AppId`'s, or the last part of the
    /// framework app's id (`org.pikkoos.Clock` is `Clock`).
    pub fn pap_name(&self) -> String {
        match self {
            HostApp::Legacy(app) => format!("{app:?}"),
            HostApp::Framework(entry) => entry.id.rsplit('.').next().unwrap_or(entry.id).to_owned(),
        }
    }
}

fn legacy_title(app: AppId) -> &'static str {
    match app {
        AppId::Calculator => "Calculator",
        AppId::Contacts => "Contacts",
        AppId::Notes => "Notes",
        AppId::Files => "Files",
        AppId::Viewer => "Viewer",
        AppId::Convert => "Make Plutos your desktop",
        AppId::HwCheck => "Hardware check",
        AppId::Store => "App store",
        AppId::Docs => "Docs",
        AppId::Sheets => "Sheets",
        AppId::Slides => "Slides",
        AppId::Photos => "Photos",
        AppId::Music => "Music",
        AppId::MadeApp => "App",
        AppId::Camera => "Camera",
        AppId::Recorder => "Voice recorder",
        AppId::Settings => "Settings",
        AppId::Office => "Office",
        AppId::Browser => "Plutos Browser",
        AppId::Clock => "Clock",
    }
}

fn legacy_size(app: AppId) -> (i32, i32) {
    match app {
        AppId::Calculator => (380, 600),
        AppId::Convert => (720, 560),
        AppId::HwCheck => (760, 680),
        AppId::Clock => (560, 704),
        AppId::Recorder => (560, 704),
        _ => (960, 640),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framework_apps_come_from_their_manifests() {
        for entry in pikko_apps_registry::APPS {
            let app = HostApp::Framework(entry);
            assert_eq!(app.app_id(), entry.id);
            assert_eq!(app.command(), entry.command);
            assert_eq!(app.title(), entry.name);
            assert_eq!(app.default_size(), (entry.width, entry.height));
            assert_eq!(app.legacy(), None);
            assert!(entry.id.ends_with(&format!(".{}", app.pap_name())));
            assert_ne!(app, AppId::Notes);
        }
        let notes = HostApp::from(AppId::Notes);
        assert_eq!(notes, AppId::Notes);
        assert_eq!(notes.pap_name(), "Notes");
        assert_eq!(notes.command(), "notes");
        assert_eq!(HostApp::from(AppId::Clock).default_size(), (560, 704));
    }
}
