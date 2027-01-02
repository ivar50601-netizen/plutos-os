//! `pikko-appsrc-helper`: a short-lived process. One fixed command in, JSON lines out, exit.
//! It reads no stdin and, in a release build, none of our own environment.

mod events;
mod packagekit;
mod protocol;
mod ratings;
mod shelf;
mod snap;
mod web;

#[cfg(target_os = "linux")]
mod flatpak;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use pikko_appsrc::{AppRef, Progress, Source, SourceBackend, SourceError};

/// The Snap source installs the apt package `snapd` through the Ubuntu source, and only on
/// the first Snap install.
impl snap::AptSide for packagekit::PackageKitBackend {
    fn download_size(&self, package: &str) -> Result<u64, SourceError> {
        self.download_size_of(package)
    }
    fn install(
        &self,
        package: &str,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), SourceError> {
        let app = AppRef::parse(Source::Apt, package).map_err(|_| SourceError::NotFound)?;
        SourceBackend::install(self, &app, progress)
    }
}

fn backends() -> Vec<Box<dyn SourceBackend>> {
    #[allow(unused_mut)]
    let mut v: Vec<Box<dyn SourceBackend>> = vec![
        Box::new(packagekit::PackageKitBackend::new_for_this_build()),
        Box::new(snap::SnapBackend::new_for_this_build(Box::new(
            packagekit::PackageKitBackend::new_for_this_build(),
        ))),
    ];
    #[cfg(target_os = "linux")]
    v.insert(0, Box::new(flatpak::FlatpakBackend::new()));
    v
}

/// The real network and the person's own cache folder.
fn shelf() -> shelf::Shelf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/nonexistent"));
    let web = web::Web::new(web::WebConfig {
        fetch: Arc::new(web::http_fetch),
        cache: home.join(".cache/pikko/store"),
        budget: Duration::from_secs(25),
    });
    shelf::Shelf::new(web, web::now())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let code = protocol::run(&args, &backends(), &shelf(), &mut out);
    std::process::exit(code);
}
