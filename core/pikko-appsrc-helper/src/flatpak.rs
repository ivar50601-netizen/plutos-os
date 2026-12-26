//! Flathub through libflatpak. User installation only: no root, no polkit, and an
//! undo is one `uninstall`. Only this module links libflatpak.

use crate::web::sha_hex;
use libflatpak::prelude::*;
use libflatpak::{
    Installation, InstalledRef, RefKind, Remote, Transaction, TransactionOperationType, gio, glib,
};
use pikko_appsrc::details::parse_details;
use pikko_appsrc::{
    AppEntry, AppRef, AppUpdate, Details, InstallPlan, InstalledApp, Metadata, Pin, Progress,
    Source, SourceBackend, SourceError, UpdatePlan, answers_in_words, gained_in_words, grants_text,
    parse_appstream, permissions_in_words, search,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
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

fn installed_name(r: &InstalledRef, id: &str) -> String {
    r.appdata_name()
        .map(|n| n.to_string())
        .unwrap_or_else(|| id.to_string())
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

/// The app from Flathub's stable branch that is installed here.
fn installed_here(inst: &Installation, id: &str) -> Result<InstalledRef, SourceError> {
    inst.installed_ref(
        RefKind::App,
        id,
        Some(&arch()),
        Some("stable"),
        gio::Cancellable::NONE,
    )
    .map_err(map_err)
}

/// The newest commit of every app Flathub has, by app id. This is the one list
/// everyone gets, so Flathub isn't told which apps are installed here.
fn newest_commits(inst: &Installation) -> Result<HashMap<String, String>, SourceError> {
    let a = arch();
    Ok(inst
        .list_remote_refs_sync(REMOTE, gio::Cancellable::NONE)
        .map_err(map_err)?
        .into_iter()
        .filter(|r| r.kind() == RefKind::App)
        .filter(|r| r.branch().as_deref() == Some("stable"))
        .filter(|r| r.arch().as_deref() == Some(a.as_str()))
        .filter_map(|r| Some((r.name()?.to_string(), r.commit()?.to_string())))
        .collect())
}

/// What a transaction would download and take up, without downloading it.
fn sizes(t: &Transaction) -> Result<(u64, u64), glib::Error> {
    look(t, |t| {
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
        s
    })
    .map(Option::unwrap_or_default)
}

/// Works out what a transaction would do, reads it with `f`, and stops there:
/// nothing is downloaded. `None` when there was nothing to do.
fn look<T: 'static>(
    t: &Transaction,
    f: impl Fn(&Transaction) -> T + 'static,
) -> Result<Option<T>, glib::Error> {
    let seen = Rc::new(RefCell::new(None));
    let put = seen.clone();
    t.connect_ready(move |t| {
        *put.borrow_mut() = Some(f(t));
        false
    });
    let run = t.run(gio::Cancellable::NONE);
    match (seen.take(), run) {
        (Some(v), _) => Ok(Some(v)),
        (None, Ok(())) => Ok(None),
        (None, Err(e)) => Err(e),
    }
}

/// The metadata of the one app a transaction would update, `rs` at `commit`.
/// `None` when it would touch any other app, or another version of this one:
/// only runtimes and their parts may come along, and Flatpak takes no
/// permission from those.
fn only_this(t: &Transaction, rs: &str, commit: &str) -> Option<String> {
    let mut found = None;
    for op in t.operations() {
        let r = op.get_ref()?;
        if r.starts_with("runtime/") {
            continue;
        }
        let right = r.as_str() == rs
            && op.operation_type() == TransactionOperationType::Update
            && op.commit().as_deref() == Some(commit)
            && found.is_none();
        if !right {
            return None;
        }
        found = Some(op.metadata()?.to_data().to_string());
    }
    found
}

/// What the words of a failed transaction are.
type Explain = Box<dyn FnOnce(glib::Error) -> SourceError>;

/// Runs a transaction made by `fill` on a thread of its own: glib objects stay
/// on the thread that made them, and progress comes back over a channel. What
/// `fill` returns explains a failure.
fn run_with_progress(
    fill: impl FnOnce(&Installation, &Transaction) -> Result<Explain, SourceError> + Send + 'static,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), SourceError> {
    let (tx, rx) = mpsc::channel::<Progress>();
    let worker = std::thread::spawn(move || -> Result<(), SourceError> {
        let inst = installation()?;
        ensure_remote(&inst)?;
        let t = new_transaction(&inst)?;
        let explain = fill(&inst, &t)?;
        t.connect_new_operation(move |_, _op, prog| {
            prog.set_update_frequency(100);
            let ptx = tx.clone();
            prog.connect_changed(move |p| {
                let percent = (!p.is_estimating()).then(|| p.progress().clamp(0, 100) as u8);
                let step = match p.status() {
                    Some(s) if !s.is_empty() => s.to_string(),
                    _ => "Installing".to_string(),
                };
                let _ = ptx.send(Progress { step, percent });
            });
        });
        t.run(gio::Cancellable::NONE).map_err(explain)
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

fn new_transaction(inst: &Installation) -> Result<Transaction, SourceError> {
    let t = Transaction::for_installation(inst, gio::Cancellable::NONE).map_err(map_err)?;
    t.set_no_interaction(true);
    // The fixture app's runtime isn't in the fixture repo; one check puts one there.
    #[cfg(feature = "test-hooks")]
    if std::env::var_os("PIKKO_FLATPAK_PARTS").is_none() {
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
        let mut steps = vec![
            "Download the app".to_string(),
            "Add it to your apps".to_string(),
        ];
        let (download_size, installed_size) = match sizes(&t) {
            Ok(s) => s,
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
        run_with_progress(
            move |_, t| {
                t.add_install(REMOTE, &rs, &[]).map_err(map_err)?;
                Ok(Box::new(map_err) as Explain)
            },
            progress,
        )
    }

    fn updates(&self) -> Result<Vec<AppUpdate>, SourceError> {
        let inst = installation()?;
        let here = inst
            .list_installed_refs_by_kind(RefKind::App, gio::Cancellable::NONE)
            .map_err(map_err)?;
        let from_flathub: Vec<&InstalledRef> = here
            .iter()
            .filter(|r| r.origin().as_deref() == Some(REMOTE))
            .filter(|r| r.branch().as_deref() == Some("stable"))
            .collect();
        if from_flathub.is_empty() {
            return Ok(Vec::new());
        }
        let newest = newest_commits(&inst)?;
        let mut out = Vec::new();
        for r in from_flathub {
            let Some(id) = r.name() else { continue };
            let Ok(app) = AppRef::parse(Source::Flatpak, &id) else {
                continue;
            };
            let waiting = newest
                .get(id.as_str())
                .is_some_and(|c| r.commit().is_some_and(|have| have != c.as_str()));
            if waiting {
                out.push(AppUpdate {
                    app,
                    name: installed_name(r, &id),
                    version: r
                        .appdata_version()
                        .map(|v| v.to_string())
                        .unwrap_or_default(),
                });
            }
        }
        Ok(out)
    }

    fn plan_update(&self, app: &AppRef) -> Result<UpdatePlan, SourceError> {
        let inst = installation()?;
        let here = installed_here(&inst, &app.id)?;
        let from = here.commit().ok_or(SourceError::NotFound)?.to_string();
        let newest = newest_commits(&inst)?;
        let to = newest.get(&app.id).ok_or(SourceError::NotFound)?.clone();
        if from == to {
            return Err(SourceError::UpToDate);
        }
        let old = here
            .load_metadata(gio::Cancellable::NONE)
            .map_err(map_err)?;
        let rs = ref_string(&app.id);
        let update = || -> Result<Transaction, SourceError> {
            let t = new_transaction(&inst)?;
            t.add_update(&rs, &[], Some(&to)).map_err(map_err)?;
            Ok(t)
        };
        // What it may do is read from the very version that is pinned.
        let (this, commit) = (rs.clone(), to.clone());
        let new = look(&update()?, move |t| only_this(t, &this, &commit))
            .map_err(map_err)?
            .flatten()
            .ok_or_else(|| SourceError::Other("Something went wrong with Flathub.".into()))?;
        let (download_size, installed_size) = sizes(&update()?).map_err(map_err)?;
        Ok(UpdatePlan {
            plan: InstallPlan {
                app: app.clone(),
                name: installed_name(&here, &app.id),
                download_size,
                installed_size,
                permissions: gained_in_words(&String::from_utf8_lossy(&old), &new),
                answers: Vec::new(),
                needs_snapd: false,
                steps: vec!["Download the new version".to_string()],
            },
            pin: Pin {
                from,
                to,
                grants: sha_hex(&grants_text(&new)),
            },
        })
    }

    fn update(
        &self,
        app: &AppRef,
        pin: &Pin,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<(), SourceError> {
        let want = pin.to.clone();
        let (id, pin) = (app.id.clone(), pin.clone());
        run_with_progress(
            move |inst, t| {
                // What it gains was told against the version that was here then.
                let here = installed_here(inst, &id)?;
                if here.commit().as_deref() != Some(pin.from.as_str()) {
                    return Err(SourceError::Changed);
                }
                let rs = ref_string(&id);
                t.add_update(&rs, &[], Some(&pin.to)).map_err(map_err)?;
                // The last look, with everything worked out and nothing
                // downloaded: go on only with exactly what was asked about.
                let agreed = Rc::new(Cell::new(None));
                let put = agreed.clone();
                t.connect_ready(move |t| {
                    let same = only_this(t, &rs, &pin.to)
                        .is_some_and(|new| sha_hex(&grants_text(&new)) == pin.grants);
                    put.set(Some(same));
                    same
                });
                Ok(Box::new(move |e| match (agreed.get(), map_err(e)) {
                    (Some(true), e) => e,
                    // Before that look, only what trying again can mend is
                    // said as it is; else the version isn't there any more.
                    (
                        None,
                        e @ (SourceError::Offline
                        | SourceError::Busy
                        | SourceError::Denied
                        | SourceError::DiskFull),
                    ) => e,
                    _ => SourceError::Changed,
                }) as Explain)
            },
            progress,
        )?;
        // "Updated" is only said of the version that was asked about.
        let here = installed_here(&installation()?, &app.id)?;
        if here.commit().as_deref() == Some(want.as_str()) {
            Ok(())
        } else {
            Err(SourceError::Changed)
        }
    }

    /// The icon in the catalogue, else the one the app installed.
    fn icon(&self, app: &AppRef) -> Option<PathBuf> {
        let inst = installation().ok()?;
        let name = format!("{}.png", app.id);
        let exported = inst.path()?.path()?.join("exports/share/icons/hicolor");
        let catalogue = catalogue(&inst).map(|c| c.icon_dir.join(&name));
        catalogue
            .into_iter()
            .chain(
                ["128x128", "256x256", "64x64"].map(|s| exported.join(s).join("apps").join(&name)),
            )
            .find(|p| p.is_file())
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
            let name = installed_name(&r, &id);
            out.push(InstalledApp { app, name });
        }
        Ok(out)
    }
}
