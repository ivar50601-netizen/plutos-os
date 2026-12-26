//! Flathub through libflatpak. User installation only: no root, no polkit, and an
//! undo is one `uninstall`. Only this module links libflatpak.

use libflatpak::prelude::*;
use libflatpak::{Installation, RefKind, Remote, Transaction, TransactionOperationType, gio, glib};
use pikko_appsrc::details::parse_details;
use pikko_appsrc::{
    AppEntry, AppRef, Details, InstallPlan, InstalledApp, Metadata, Progress, Source,
    SourceBackend, SourceError, answers_in_words, parse_appstream, permissions_in_words, search,
};
use std::cell::Cell;
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;

const REMOTE: &str = "flathub";
const FLATHUB_REPO_FILE: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";
const COMPONENT_END: &[u8] = b"</component>";
/// Hard cap on the matches kept while streaming the catalogue.
const KEEP_MAX: usize = 4000;

pub struct FlatpakBackend;

impl FlatpakBackend {
    pub fn new() -> Self {
        FlatpakBackend
    }
}

/// The one place the repo location comes from. Only a test build may change it.
fn repo_file_uri() -> String {
    #[cfg(feature = "test-hooks")]
    if let Ok(u) = std::env::var("PIKKO_FLATHUB_URL") {
        return u;
    }
    FLATHUB_REPO_FILE.to_string()
}

fn map_err(e: glib::Error) -> SourceError {
    #[cfg(feature = "test-hooks")]
    eprintln!("flatpak error: {e}");
    use libflatpak::Error as F;
    let io = |k: gio::IOErrorEnum| e.matches(k);
    if e.matches(F::OutOfSpace) || io(gio::IOErrorEnum::NoSpace) {
        SourceError::DiskFull
    } else if io(gio::IOErrorEnum::Cancelled) || e.matches(F::Aborted) {
        SourceError::Interrupted
    } else if e.matches(F::RefNotFound)
        || e.matches(F::RemoteNotFound)
        || e.matches(F::NotInstalled)
        || e.matches(F::InvalidRef)
    {
        SourceError::NotFound
    } else if e.matches(F::PermissionDenied)
        || e.matches(F::NotAuthorized)
        || e.matches(F::AuthenticationFailed)
    {
        SourceError::Denied
    } else if e.matches(F::AlreadyInstalled) {
        SourceError::Other("That app is already installed.".into())
    } else if io(gio::IOErrorEnum::HostNotFound)
        || io(gio::IOErrorEnum::HostUnreachable)
        || io(gio::IOErrorEnum::NetworkUnreachable)
        || io(gio::IOErrorEnum::ConnectionRefused)
        || io(gio::IOErrorEnum::TimedOut)
        || io(gio::IOErrorEnum::NotConnected)
        || io(gio::IOErrorEnum::ProxyFailed)
        || is_network_text(e.message())
    {
        SourceError::Offline
    } else if e.message().contains("No remote refs found")
        || e.message().contains("not found in remote")
    {
        SourceError::NotFound
    } else {
        SourceError::Other("Something went wrong with Flathub.".into())
    }
}

fn is_network_text(m: &str) -> bool {
    [
        "Unable to load summary",
        "Could not resolve",
        "Failed to connect",
        "Network is unreachable",
        "Temporary failure in name resolution",
    ]
    .iter()
    .any(|p| m.contains(p))
}

fn installation() -> Result<Installation, SourceError> {
    Installation::new_user(gio::Cancellable::NONE).map_err(map_err)
}

fn arch() -> String {
    libflatpak::default_arch()
        .map(|a| a.to_string())
        .unwrap_or_else(|| "x86_64".into())
}

fn ref_string(id: &str) -> String {
    format!("app/{id}/{}/stable", arch())
}

fn ensure_remote(inst: &Installation) -> Result<Remote, SourceError> {
    if let Ok(r) = inst.remote_by_name(REMOTE, gio::Cancellable::NONE) {
        return Ok(r);
    }
    let (bytes, _) = gio::File::for_uri(&repo_file_uri())
        .load_bytes(gio::Cancellable::NONE)
        .map_err(map_err)?;
    let remote = Remote::from_file(REMOTE, &bytes).map_err(map_err)?;
    #[cfg(feature = "test-hooks")]
    remote.set_gpg_verify(false);
    inst.add_remote(&remote, true, gio::Cancellable::NONE)
        .map_err(map_err)?;
    inst.remote_by_name(REMOTE, gio::Cancellable::NONE)
        .map_err(map_err)
}

struct Catalogue {
    xml_gz: PathBuf,
    icon_dir: PathBuf,
}

fn catalogue(inst: &Installation) -> Option<Catalogue> {
    let remote = inst.remote_by_name(REMOTE, gio::Cancellable::NONE).ok()?;
    let a = arch();
    let dir = remote.appstream_dir(Some(&a))?.path()?;
    let xml_gz = dir.join("appstream.xml.gz");
    xml_gz.is_file().then(|| Catalogue {
        icon_dir: dir.join("icons").join("128x128"),
        xml_gz,
    })
}

/// Calls `f` with each `<component>…</component>` chunk, so the catalogue is never held whole.
fn each_component(mut r: impl Read, mut f: impl FnMut(&str)) -> std::io::Result<()> {
    let mut pending: Vec<u8> = Vec::new();
    let mut block = [0u8; 64 * 1024];
    loop {
        let n = r.read(&mut block)?;
        if n == 0 {
            return Ok(());
        }
        pending.extend_from_slice(&block[..n]);
        while let Some(pos) = pending
            .windows(COMPONENT_END.len())
            .position(|w| w == COMPONENT_END)
        {
            let end = pos + COMPONENT_END.len();
            f(&String::from_utf8_lossy(&pending[..end]));
            pending.drain(..end);
        }
    }
}

fn read_catalogue(c: &Catalogue, mut each: impl FnMut(Vec<AppEntry>)) -> Result<(), SourceError> {
    read_components(c, |chunk| {
        each(parse_appstream(chunk, &c.icon_dir, Source::Flatpak))
    })
}

fn read_components(c: &Catalogue, each: impl FnMut(&str)) -> Result<(), SourceError> {
    let file =
        std::fs::File::open(&c.xml_gz).map_err(|_| SourceError::Unavailable(Source::Flatpak))?;
    let gz = flate2::read::GzDecoder::new(std::io::BufReader::new(file));
    each_component(gz, each).map_err(|_| SourceError::Unavailable(Source::Flatpak))
}

fn app_name(inst: &Installation, id: &str) -> String {
    let mut found = None;
    if let Some(c) = catalogue(inst) {
        let _ = read_catalogue(&c, |entries| {
            if found.is_none() {
                found = entries.into_iter().find(|e| e.app.id == id).map(|e| e.name);
            }
        });
    }
    found.unwrap_or_else(|| id.to_string())
}

fn new_transaction(inst: &Installation) -> Result<Transaction, SourceError> {
    let t = Transaction::for_installation(inst, gio::Cancellable::NONE).map_err(map_err)?;
    t.set_no_interaction(true);
    #[cfg(feature = "test-hooks")]
    {
        t.set_disable_dependencies(true);
        t.set_disable_related(true);
    }
    Ok(t)
}

impl SourceBackend for FlatpakBackend {
    fn source(&self) -> Source {
        Source::Flatpak
    }

    fn refresh(&self) -> Result<(), SourceError> {
        let inst = installation()?;
        ensure_remote(&inst)?;
        let a = arch();
        inst.update_appstream_sync(REMOTE, Some(&a), gio::Cancellable::NONE)
            .map_err(map_err)
    }

    fn search(&self, query: &str, limit: usize) -> Result<Vec<AppEntry>, SourceError> {
        let inst = installation()?;
        if catalogue(&inst).is_none() {
            self.refresh()?;
        }
        let c = catalogue(&inst).ok_or(SourceError::Unavailable(Source::Flatpak))?;
        let mut keep: Vec<AppEntry> = Vec::new();
        read_catalogue(&c, |entries| {
            for e in entries {
                if keep.len() < KEEP_MAX && !search(std::slice::from_ref(&e), query, 1).is_empty() {
                    keep.push(e);
                }
            }
        })?;
        Ok(search(&keep, query, limit).into_iter().cloned().collect())
    }

    fn details(&self, ids: &[String]) -> Result<Vec<Details>, SourceError> {
        let inst = installation()?;
        if catalogue(&inst).is_none() {
            self.refresh()?;
        }
        let c = catalogue(&inst).ok_or(SourceError::Unavailable(Source::Flatpak))?;
        let mut found: Vec<Option<Details>> = vec![None; ids.len()];
        read_components(&c, |chunk| {
            // a cheap text check first: only components that may be wanted are parsed
            if !ids.iter().any(|id| chunk.contains(id.as_str())) {
                return;
            }
            let Some(d) = parse_details(chunk, &c.icon_dir, Source::Flatpak) else {
                return;
            };
            if let Some(i) = ids.iter().position(|id| *id == d.entry.app.id) {
                found[i].get_or_insert(d);
            }
        })?;
        Ok(found.into_iter().flatten().collect())
    }

    fn plan(&self, app: &AppRef) -> Result<InstallPlan, SourceError> {
        let inst = installation()?;
        ensure_remote(&inst)?;
        let rs = ref_string(&app.id);
        let fp_ref = libflatpak::Ref::parse(&rs).map_err(map_err)?;

        // Permissions first: if the app is not on the remote this is where we find out.
        let meta = inst
            .fetch_remote_metadata_sync(REMOTE, &fp_ref, gio::Cancellable::NONE)
            .map_err(map_err)?;
        let text = String::from_utf8_lossy(&meta).into_owned();
        let permissions = permissions_in_words(&Metadata::Flatpak(&text));
        let answers = answers_in_words(&Metadata::Flatpak(&text));

        // Sizes: let the transaction resolve what is needed, then stop before any download.
        let t = new_transaction(&inst)?;
        t.add_install(REMOTE, &rs, &[]).map_err(map_err)?;
        let sums = Rc::new(Cell::new((0u64, 0u64)));
        let resolved = Rc::new(Cell::new(false));
        {
            let (sums, resolved) = (sums.clone(), resolved.clone());
            t.connect_ready(move |t| {
                let mut s = (0u64, 0u64);
                for op in t.operations() {
                    if matches!(
                        op.operation_type(),
                        TransactionOperationType::Install
                            | TransactionOperationType::Update
                            | TransactionOperationType::InstallBundle
                    ) {
                        s.0 += op.download_size();
                        s.1 += op.installed_size();
                    }
                }
                sums.set(s);
                resolved.set(true);
                false // stop here: nothing is downloaded
            });
        }
        let mut steps = vec![
            "Download the app".to_string(),
            "Add it to your apps".to_string(),
        ];
        let (download_size, installed_size) = match t.run(gio::Cancellable::NONE) {
            Ok(()) => sums.get(),
            Err(_) if resolved.get() => sums.get(),
            Err(e) => {
                // The transaction could not resolve (offline): the app ref alone, "about".
                let e = map_err(e);
                match inst.fetch_remote_size_sync(REMOTE, &fp_ref, gio::Cancellable::NONE) {
                    Ok(s) => {
                        steps.push("These sizes are about right: they count the app alone.".into());
                        s
                    }
                    Err(_) => return Err(e),
                }
            }
        };
        Ok(InstallPlan {
            app: app.clone(),
            name: app_name(&inst, &app.id),
            download_size,
            installed_size,
            permissions,
            answers,
            needs_snapd: false,
            steps,
        })
    }

    fn install(&self, app: &AppRef, progress: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        let rs = ref_string(&app.id);
        let (tx, rx) = mpsc::channel::<Progress>();
        // glib objects stay on the thread that made them; progress comes back over a channel.
        let worker = std::thread::spawn(move || -> Result<(), SourceError> {
            let inst = installation()?;
            ensure_remote(&inst)?;
            let t = new_transaction(&inst)?;
            t.add_install(REMOTE, &rs, &[]).map_err(map_err)?;
            let ptx = tx.clone();
            t.connect_new_operation(move |_, _op, prog| {
                prog.set_update_frequency(100);
                let ptx = ptx.clone();
                prog.connect_changed(move |p| {
                    let percent = (!p.is_estimating()).then(|| p.progress().clamp(0, 100) as u8);
                    let step = match p.status() {
                        Some(s) if !s.is_empty() => s.to_string(),
                        _ => "Installing".to_string(),
                    };
                    let _ = ptx.send(Progress { step, percent });
                });
            });
            t.run(gio::Cancellable::NONE).map_err(map_err)
        });
        for p in rx {
            progress(p);
        }
        worker.join().unwrap_or_else(|_| {
            Err(SourceError::Other(
                "Something went wrong with Flathub.".into(),
            ))
        })
    }

    fn uninstall(&self, app: &AppRef) -> Result<(), SourceError> {
        let inst = installation()?;
        let installed = inst
            .list_installed_refs_by_kind(RefKind::App, gio::Cancellable::NONE)
            .map_err(map_err)?;
        let found = installed
            .iter()
            .find(|r| r.name().is_some_and(|n| n == app.id))
            .and_then(|r| r.format_ref())
            .ok_or(SourceError::NotFound)?;
        let t = new_transaction(&inst)?;
        t.add_uninstall(&found).map_err(map_err)?;
        t.run(gio::Cancellable::NONE).map_err(map_err)
    }

    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
        let inst = installation()?;
        let refs = inst
            .list_installed_refs_by_kind(RefKind::App, gio::Cancellable::NONE)
            .map_err(map_err)?;
        let mut out = Vec::new();
        for r in refs {
            let Some(id) = r.name() else { continue };
            let Ok(app) = AppRef::parse(Source::Flatpak, &id) else {
                continue;
            };
            let name = r
                .appdata_name()
                .map(|n| n.to_string())
                .unwrap_or_else(|| id.to_string());
            out.push(InstalledApp { app, name });
        }
        Ok(out)
    }
}
