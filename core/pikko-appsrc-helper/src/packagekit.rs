//! Ubuntu's own archive through PackageKit on the system bus, and nothing else: never
//! `apt-get`, never `sudo`. PackageKit asks polkit, and polkit's own window is where the
//! person types a password. Names, summaries, categories and icons come from the AppStream
//! catalogue (DEP-11 YAML, which is what Ubuntu ships; XML too if a system has it).
//! PackageKit supplies versions and sizes. Only packages with a `desktop-application`
//! component are ever shown, so libraries never appear.
//!
//! Filter and transaction-flag values are `1 << n` where `n` is the enum value in
//! PackageKit's `pk-enum.h` (read from libpackagekit-glib2-dev on Ubuntu 26.04).

use futures_util::StreamExt;
use pikko_appsrc::details::{
    NOTE_BLOCKS_MAX, PICTURES_MAX, Picture, PictureFile, Release, blocks_from_markup, newest,
    parse_details, tidy,
};
use pikko_appsrc::{
    AppEntry, AppRef, Details, InstallPlan, InstalledApp, Metadata, Progress, Source,
    SourceBackend, SourceError, answers_in_words, parse_appstream, permissions_in_words, search,
};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use zbus::message::Type as MsgType;
use zbus::zvariant::DynamicType;
use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant};

const DEST: &str = "org.freedesktop.PackageKit";
const MANAGER_PATH: &str = "/org/freedesktop/PackageKit";
const MANAGER_IFACE: &str = "org.freedesktop.PackageKit";
const TX_IFACE: &str = "org.freedesktop.PackageKit.Transaction";
const SYSTEM_BUS: &str = "unix:path=/run/dbus/system_bus_socket";

// pk-enum.h: PkFilterEnum (bit = 1 << value)
const F_INSTALLED: u64 = 1 << 2;
const F_GUI: u64 = 1 << 6;
const F_NEWEST: u64 = 1 << 16;
const F_ARCH: u64 = 1 << 18;
const F_NOT_SOURCE: u64 = 1 << 21;
// pk-enum.h: PkTransactionFlagEnum
const TF_ONLY_TRUSTED: u64 = 1 << 1;
const TF_SIMULATE: u64 = 1 << 2;
// pk-enum.h: PkInfoEnum
const INFO_INSTALLED: u32 = 1;
const INFO_UPDATING: u32 = 11;
const INFO_INSTALLING: u32 = 12;
const INFO_REMOVING: u32 = 13;
const INFO_DOWNLOADING: u32 = 10;
const INFO_INSTALL: u32 = 27;
// pk-enum.h: PkExitEnum
const EXIT_SUCCESS: u32 = 1;
const EXIT_CANCELLED: u32 = 3;
// pk-enum.h: PkErrorEnum
const E_NO_NETWORK: u32 = 2;
const E_PACKAGE_NOT_FOUND: u32 = 8;
const E_DEP_RESOLUTION_FAILED: u32 = 13;
const E_TRANSACTION_CANCELLED: u32 = 17;
const E_CANNOT_REMOVE_SYSTEM_PACKAGE: u32 = 20;
const E_CANNOT_GET_LOCK: u32 = 26;
const E_NO_SPACE_ON_DEVICE: u32 = 46;
const E_NOT_AUTHORIZED: u32 = 48;
const E_UNFINISHED_TRANSACTION: u32 = 66;
const E_LOCK_REQUIRED: u32 = 67;

/// Results kept from PackageKit before the AppStream filter, so a one-letter search stays small.
const CANDIDATES_MAX: usize = 400;

/// Where the bus and the catalogue are. Production uses `new()`; tests point it elsewhere.
#[derive(Clone)]
pub struct Config {
    pub bus_address: String,
    /// A private peer-to-peer socket instead of a message bus (tests only).
    pub p2p: bool,
    /// Folders holding `yaml/`, `xml/` and `icons/` catalogue data.
    pub catalogue_roots: Vec<PathBuf>,
    /// Icon themes searched when a component names only a stock icon.
    pub stock_icon_roots: Vec<PathBuf>,
}

impl Config {
    pub fn system() -> Config {
        Config {
            bus_address: SYSTEM_BUS.to_string(),
            p2p: false,
            catalogue_roots: vec![
                PathBuf::from("/var/lib/swcatalog"),
                PathBuf::from("/usr/share/swcatalog"),
            ],
            stock_icon_roots: vec![PathBuf::from("/usr/share/icons/hicolor")],
        }
    }
}

pub struct PackageKitBackend {
    cfg: Config,
}

impl PackageKitBackend {
    /// The system bus and catalogue. Only a test build may change them, by the standard
    /// `DBUS_SYSTEM_BUS_ADDRESS` and by `PIKKO_SWCATALOG`; a release build reads neither.
    pub fn new_for_this_build() -> Self {
        #[allow(unused_mut)]
        let mut cfg = Config::system();
        #[cfg(feature = "test-hooks")]
        {
            if let Ok(a) = std::env::var("DBUS_SYSTEM_BUS_ADDRESS") {
                cfg.bus_address = a;
            }
            if let Ok(d) = std::env::var("PIKKO_SWCATALOG") {
                cfg.catalogue_roots = vec![PathBuf::from(d)];
            }
        }
        Self::with_config(cfg)
    }

    pub fn with_config(cfg: Config) -> Self {
        PackageKitBackend { cfg }
    }

    /// What installing the package `name` would download, for the Snap source's plan
    /// (`snapd` is not a desktop app, so `plan` itself, which needs AppStream, cannot say).
    pub fn download_size_of(&self, name: &str) -> Result<u64, SourceError> {
        AppRef::parse(Source::Apt, name).map_err(|_| SourceError::NotFound)?;
        block(async {
            let conn = connect(&self.cfg).await?;
            simulated_download(&conn, name).await
        })
    }
}

// ---------------------------------------------------------------------------------------
// The bus

fn block<F: Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a small runtime")
        .block_on(f)
}

fn unavailable() -> SourceError {
    SourceError::Unavailable(Source::Apt)
}

fn other() -> SourceError {
    SourceError::Other("Something went wrong with Ubuntu's app installer.".into())
}

/// A bus error becomes a plain error. Nothing from PackageKit's text is kept.
fn map_zbus(e: zbus::Error) -> SourceError {
    match &e {
        zbus::Error::MethodError(name, _, _) => {
            let n = name.as_str();
            if n.ends_with("ServiceUnknown")
                || n.ends_with("NameHasNoOwner")
                || n.ends_with("UnknownObject")
                || n.ends_with("UnknownMethod")
                || n.ends_with("UnknownInterface")
            {
                unavailable()
            } else if n.contains("Denied")
                || n.contains("AuthFailed")
                || n.contains("NotAuthorized")
            {
                SourceError::Denied
            } else {
                other()
            }
        }
        zbus::Error::FDO(f) => {
            use zbus::fdo::Error as F;
            match f.as_ref() {
                F::ServiceUnknown(_)
                | F::NameHasNoOwner(_)
                | F::UnknownObject(_)
                | F::UnknownMethod(_)
                | F::UnknownInterface(_)
                | F::NoServer(_)
                | F::Disconnected(_) => unavailable(),
                F::AccessDenied(_) | F::AuthFailed(_) => SourceError::Denied,
                F::NoNetwork(_) => SourceError::Offline,
                _ => other(),
            }
        }
        zbus::Error::InputOutput(_)
        | zbus::Error::Address(_)
        | zbus::Error::Handshake(_)
        | zbus::Error::InterfaceNotFound => unavailable(),
        _ => other(),
    }
}

async fn connect(cfg: &Config) -> Result<Connection, SourceError> {
    let b = zbus::connection::Builder::address(cfg.bus_address.as_str());
    let b = if cfg.p2p { b.p2p() } else { b };
    b.build().await.map_err(|_| unavailable())
}

struct Pkg {
    info: u32,
    id: String,
    summary: String,
}

impl Pkg {
    fn name(&self) -> &str {
        self.id.split(';').next().unwrap_or("")
    }
    fn version(&self) -> &str {
        self.id.split(';').nth(1).unwrap_or("")
    }
}

#[derive(Default)]
struct Outcome {
    packages: Vec<Pkg>,
    /// (package id, size in bytes) from `Details`
    sizes: Vec<(String, u64)>,
}

fn map_code(code: u32) -> SourceError {
    match code {
        E_NO_NETWORK => SourceError::Offline,
        E_NO_SPACE_ON_DEVICE => SourceError::DiskFull,
        E_TRANSACTION_CANCELLED => SourceError::Interrupted,
        E_PACKAGE_NOT_FOUND => SourceError::NotFound,
        E_NOT_AUTHORIZED => SourceError::Denied,
        E_CANNOT_GET_LOCK | E_LOCK_REQUIRED | E_UNFINISHED_TRANSACTION => SourceError::Busy,
        E_DEP_RESOLUTION_FAILED => {
            SourceError::Other("Other apps need that one, so it was left as it is.".into())
        }
        E_CANNOT_REMOVE_SYSTEM_PACKAGE => {
            SourceError::Other("That one is part of Ubuntu itself, so it can't be removed.".into())
        }
        _ => other(),
    }
}

/// One PackageKit transaction: create it, listen for its signals, call `method`, and read
/// signals until `Finished`. The listener is set up before the call, so none are missed.
async fn run_tx<B>(
    conn: &Connection,
    method: &str,
    body: &B,
    progress: &mut dyn FnMut(Progress),
) -> Result<Outcome, SourceError>
where
    B: serde::Serialize + DynamicType,
{
    let reply = conn
        .call_method(
            Some(DEST),
            MANAGER_PATH,
            Some(MANAGER_IFACE),
            "CreateTransaction",
            &(),
        )
        .await
        .map_err(map_zbus)?;
    let path: OwnedObjectPath = reply.body().deserialize().map_err(|_| other())?;

    let rule = MatchRule::builder()
        .msg_type(MsgType::Signal)
        .interface(TX_IFACE)
        .path(path.clone())
        .build()
        .map_err(|_| other())?;
    let mut stream = MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(map_zbus)?;

    // Without this hint PackageKit never asks polkit, so there would be no password window.
    let _ = conn
        .call_method(
            Some(DEST),
            &path,
            Some(TX_IFACE),
            "SetHints",
            &(vec!["interactive=true"],),
        )
        .await;
    conn.call_method(Some(DEST), &path, Some(TX_IFACE), method, body)
        .await
        .map_err(map_zbus)?;

    let mut out = Outcome::default();
    let mut error: Option<u32> = None;
    let mut step = "Installing".to_string();
    while let Some(msg) = stream.next().await {
        let msg = msg.map_err(map_zbus)?;
        let header = msg.header();
        let Some(member) = header.member().map(|m| m.as_str().to_string()) else {
            continue;
        };
        let body = msg.body();
        match member.as_str() {
            "Package" => {
                let Ok((info, id, summary)) = body.deserialize::<(u32, String, String)>() else {
                    continue;
                };
                match info {
                    INFO_DOWNLOADING => {
                        step = "Downloading".into();
                        progress(Progress {
                            step: step.clone(),
                            percent: None,
                        });
                    }
                    INFO_INSTALLING => {
                        step = "Installing".into();
                        progress(Progress {
                            step: step.clone(),
                            percent: None,
                        });
                    }
                    INFO_REMOVING => {
                        step = "Removing".into();
                        progress(Progress {
                            step: step.clone(),
                            percent: None,
                        });
                    }
                    _ => {}
                }
                out.packages.push(Pkg { info, id, summary });
            }
            "Details" => {
                let Ok(d) = body.deserialize::<HashMap<String, OwnedVariant>>() else {
                    continue;
                };
                let id = d
                    .get("package-id")
                    .and_then(|v| String::try_from(v.try_clone().ok()?).ok());
                let size = d
                    .get("size")
                    .and_then(|v| u64::try_from(v.try_clone().ok()?).ok());
                if let (Some(id), Some(size)) = (id, size) {
                    out.sizes.push((id, size));
                }
            }
            "ItemProgress" => {
                let Ok((_id, _status, pct)) = body.deserialize::<(String, u32, u32)>() else {
                    continue;
                };
                if pct <= 100 {
                    progress(Progress {
                        step: step.clone(),
                        percent: Some(pct as u8),
                    });
                }
            }
            "ErrorCode" => {
                if let Ok((code, _text)) = body.deserialize::<(u32, String)>() {
                    error.get_or_insert(code);
                }
            }
            "Finished" => {
                let exit = body
                    .deserialize::<(u32, u32)>()
                    .map(|(e, _)| e)
                    .unwrap_or(0);
                return match (error, exit) {
                    (Some(code), _) => Err(map_code(code)),
                    (None, EXIT_SUCCESS) => Ok(out),
                    (None, EXIT_CANCELLED) => Err(SourceError::Interrupted),
                    (None, _) => Err(other()),
                };
            }
            _ => {}
        }
    }
    // the connection closed before PackageKit said it was finished
    Err(SourceError::Interrupted)
}

// ---------------------------------------------------------------------------------------
// The AppStream catalogue

/// Package name -> its desktop-application component.
type Catalogue = HashMap<String, AppEntry>;

fn files_in(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            exts.iter().any(|x| n.ends_with(x)) && p.is_file()
        })
        .collect();
    v.sort();
    v
}

fn open_text(p: &Path) -> Option<Box<dyn BufRead>> {
    let f = std::fs::File::open(p).ok()?;
    let r = std::io::BufReader::new(f);
    if p.extension().is_some_and(|e| e == "gz") {
        Some(Box::new(std::io::BufReader::new(
            flate2::read::GzDecoder::new(r),
        )))
    } else {
        Some(Box::new(r))
    }
}

/// Calls `f` with each YAML document, one at a time (a big archive is never held whole).
fn each_document(mut r: impl BufRead, mut f: impl FnMut(&str)) {
    let mut doc = String::new();
    let mut line = String::new();
    loop {
        line.clear();
        match r.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.trim_end() == "---" {
            if !doc.trim().is_empty() {
                f(&doc);
            }
            doc.clear();
        } else {
            doc.push_str(&line);
        }
    }
    if !doc.trim().is_empty() {
        f(&doc);
    }
}

/// Splits XML at `</component>` so the catalogue is never held whole either.
fn each_component(mut r: impl BufRead, mut f: impl FnMut(&str)) {
    const END: &[u8] = b"</component>";
    let mut pending: Vec<u8> = Vec::new();
    let mut block = [0u8; 64 * 1024];
    loop {
        let Ok(n) = std::io::Read::read(&mut r, &mut block) else {
            return;
        };
        if n == 0 {
            return;
        }
        pending.extend_from_slice(&block[..n]);
        while let Some(pos) = pending.windows(END.len()).position(|w| w == END) {
            let end = pos + END.len();
            f(&String::from_utf8_lossy(&pending[..end]));
            pending.drain(..end);
        }
    }
}

fn pkg_line(doc: &str) -> Option<&str> {
    doc.lines()
        .find_map(|l| l.strip_prefix("Package:"))
        .map(str::trim)
}

fn safe_file_name(n: &str) -> bool {
    !n.is_empty()
        && !n.contains('/')
        && !n.contains('\\')
        && !n.starts_with('.')
        && !n.chars().any(char::is_control)
}

/// `{C: x, de: y}` or a plain string: the generic ("C") text, else English, else the first.
fn locale_text(v: &serde_yaml_ng::Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_string());
    }
    let m = v.as_mapping()?;
    for key in ["C", "en", "en_US", "en_GB"] {
        if let Some(s) = m.get(key).and_then(|x| x.as_str()) {
            return Some(s.to_string());
        }
    }
    m.values().find_map(|x| x.as_str()).map(str::to_string)
}

fn first_existing(cands: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    cands.into_iter().find(|p| p.is_file())
}

/// One DEP-11 document to an entry. Only a `desktop-application` becomes one.
fn entry_from_dep11(doc: &str, origin: &str, cfg: &Config) -> Option<AppEntry> {
    let v: serde_yaml_ng::Value = serde_yaml_ng::from_str(doc).ok()?;
    if v.get("Type")?.as_str()? != "desktop-application" {
        return None;
    }
    let pkg = v.get("Package")?.as_str()?;
    let app = AppRef::parse(Source::Apt, pkg).ok()?;
    let name = locale_text(v.get("Name")?)?;
    if name.trim().is_empty() {
        return None;
    }
    let summary = v.get("Summary").and_then(locale_text).unwrap_or_default();
    let mut e = AppEntry::new(app, &name, &summary);
    if let Some(cats) = v.get("Categories").and_then(|c| c.as_sequence()) {
        e.categories = cats
            .iter()
            .filter_map(|c| c.as_str())
            .map(|c| pikko_appsrc::model::clean(c, 60))
            .collect();
    }
    if let Some(id) = v.get("ID").and_then(|i| i.as_str()) {
        e.appstream_id = Some(pikko_appsrc::model::clean(
            id.trim_end_matches(".desktop"),
            200,
        ));
    }
    e.icon = icon_for(&v, origin, cfg);
    Some(e)
}

fn icon_for(v: &serde_yaml_ng::Value, origin: &str, cfg: &Config) -> Option<PathBuf> {
    let icon = v.get("Icon")?;
    if let Some(cached) = icon.get("cached").and_then(|c| c.as_sequence()) {
        // the largest cached size first
        let mut items: Vec<(u64, &str)> = cached
            .iter()
            .filter_map(|c| Some((c.get("width")?.as_u64()?, c.get("name")?.as_str()?)))
            .filter(|(_, n)| safe_file_name(n))
            .collect();
        items.sort_by_key(|(w, _)| std::cmp::Reverse(*w));
        for (w, n) in items {
            let found = first_existing(cfg.catalogue_roots.iter().flat_map(|r| {
                let sz = format!("{w}x{w}");
                [
                    r.join("icons").join(origin).join(&sz).join(n),
                    r.join("icons").join(&sz).join(n),
                ]
            }));
            if found.is_some() {
                return found;
            }
        }
    }
    let stock = icon.get("stock")?.as_str().filter(|s| safe_file_name(s))?;
    first_existing(cfg.stock_icon_roots.iter().flat_map(|r| {
        ["128x128", "64x64", "48x48"]
            .into_iter()
            .map(move |sz| r.join(sz).join("apps").join(format!("{stock}.png")))
    }))
}

/// One listing's text, as it is in a catalogue file.
enum Listing<'a> {
    Dep11 {
        doc: &'a str,
        origin: &'a str,
        /// Where the file says its pictures are.
        media: &'a str,
    },
    Xml {
        chunk: &'a str,
        icon_dir: &'a Path,
    },
}

/// Calls `f` with every listing in the catalogue files; says whether there are any files.
fn each_listing(cfg: &Config, mut f: impl FnMut(Listing)) -> bool {
    let mut has_data = false;
    for root in &cfg.catalogue_roots {
        for file in files_in(
            &root.join("yaml"),
            &[".yml", ".yaml", ".yml.gz", ".yaml.gz"],
        ) {
            has_data = true;
            let Some(r) = open_text(&file) else { continue };
            let mut origin = String::new();
            let mut media = String::new();
            each_document(r, |doc| {
                if doc.lines().any(|l| l.starts_with("File: DEP-11")) {
                    let value = |key: &str| {
                        doc.lines()
                            .find_map(|l| l.strip_prefix(key))
                            .map(|o| o.trim().trim_matches(['\'', '"']).to_string())
                            .unwrap_or_default()
                    };
                    origin = value("Origin:");
                    media = value("MediaBaseUrl:");
                    return;
                }
                f(Listing::Dep11 {
                    doc,
                    origin: &origin,
                    media: &media,
                });
            });
        }
        for file in files_in(&root.join("xml"), &[".xml", ".xml.gz"]) {
            has_data = true;
            let Some(r) = open_text(&file) else { continue };
            let icon_dir = root.join("icons").join("64x64");
            each_component(r, |chunk| {
                f(Listing::Xml {
                    chunk,
                    icon_dir: &icon_dir,
                });
            });
        }
    }
    has_data
}

/// Reads the catalogue for the wanted package names (`None` = every app).
fn load_catalogue(cfg: &Config, wanted: Option<&HashSet<String>>) -> Catalogue {
    let mut apps = Catalogue::new();
    each_listing(cfg, |l| match l {
        Listing::Dep11 { doc, origin, .. } => {
            // a cheap text check first: only wanted documents are parsed as YAML
            let Some(pkg) = pkg_line(doc) else { return };
            if wanted.is_some_and(|w| !w.contains(pkg)) || apps.contains_key(pkg) {
                return;
            }
            if let Some(e) = entry_from_dep11(doc, origin, cfg) {
                apps.insert(e.app.id.clone(), e);
            }
        }
        Listing::Xml { chunk, icon_dir } => {
            for e in parse_appstream(chunk, icon_dir, Source::Apt) {
                if wanted.is_none_or(|w| w.contains(&e.app.id)) {
                    apps.entry(e.app.id.clone()).or_insert(e);
                }
            }
        }
    });
    apps
}

/// A DEP-11 document as an app's page: `entry_from_dep11` and the longer texts.
fn details_from_dep11(doc: &str, origin: &str, media: &str, cfg: &Config) -> Option<Details> {
    let mut d = Details::new(entry_from_dep11(doc, origin, cfg)?);
    let v: serde_yaml_ng::Value = serde_yaml_ng::from_str(doc).ok()?;
    let blocks = |v: Option<&serde_yaml_ng::Value>| {
        v.and_then(locale_text)
            .map(|t| blocks_from_markup(&t))
            .unwrap_or_default()
    };
    let list = |v: &serde_yaml_ng::Value, key: &str| {
        v.get(key)
            .and_then(|x| x.as_sequence())
            .cloned()
            .unwrap_or_default()
    };
    d.description = blocks(v.get("Description"));
    d.entry.publisher = v
        .get("Developer")
        .and_then(|x| x.get("name"))
        .or_else(|| v.get("DeveloperName"))
        .and_then(locale_text)
        .map(|n| tidy(&n, 100));
    d.license = v
        .get("ProjectLicense")
        .and_then(|l| l.as_str())
        .map(|l| tidy(l, 200));
    let releases = list(&v, "Releases");
    d.releases = newest(
        releases
            .iter()
            .filter_map(|r| {
                let mut notes = blocks(r.get("description"));
                notes.truncate(NOTE_BLOCKS_MAX);
                Some(Release {
                    version: tidy(r.get("version")?.as_str()?, 60),
                    date_unix: r.get("unix-timestamp").and_then(|t| t.as_i64()),
                    notes,
                })
            })
            .collect(),
    );
    let file = |i: &serde_yaml_ng::Value| {
        let at = i.get("url")?.as_str()?;
        Some(PictureFile {
            url: if at.starts_with("https://") {
                at.to_string()
            } else {
                format!("{}/{at}", media.trim_end_matches('/'))
            },
            width: i.get("width").and_then(|w| w.as_u64()).unwrap_or(0) as u32,
        })
    };
    for s in list(&v, "Screenshots").iter().take(PICTURES_MAX) {
        let mut files: Vec<PictureFile> = list(s, "thumbnails")
            .iter()
            .filter_map(file)
            .take(12)
            .collect();
        files.extend(s.get("source-image").and_then(file));
        if files.is_empty() {
            continue;
        }
        let caption = s.get("caption").and_then(locale_text).unwrap_or_default();
        let p = Picture {
            caption: tidy(&caption, 200),
            files,
        };
        if s.get("default").and_then(|x| x.as_bool()) == Some(true) {
            d.pictures.insert(0, p);
        } else {
            d.pictures.push(p);
        }
    }
    Some(d)
}

fn has_catalogue_files(cfg: &Config) -> bool {
    cfg.catalogue_roots.iter().any(|r| {
        !files_in(&r.join("yaml"), &[".yml", ".yaml", ".yml.gz", ".yaml.gz"]).is_empty()
            || !files_in(&r.join("xml"), &[".xml", ".xml.gz"]).is_empty()
    })
}

// ---------------------------------------------------------------------------------------
// The backend

fn checked(app: &AppRef) -> Result<&str, SourceError> {
    AppRef::parse(Source::Apt, &app.id).map_err(|_| SourceError::NotFound)?;
    if app.source != Source::Apt {
        return Err(SourceError::NotFound);
    }
    Ok(&app.id)
}

fn no_progress(_: Progress) {}

/// The package with exactly this name from a PackageKit search.
async fn find_package(
    conn: &Connection,
    name: &str,
    filter: u64,
    want_installed: bool,
) -> Result<Option<Pkg>, SourceError> {
    let out = run_tx(conn, "SearchNames", &(filter, vec![name]), &mut no_progress).await?;
    Ok(out
        .packages
        .into_iter()
        .filter(|p| p.name() == name)
        .find(|p| (p.info == INFO_INSTALLED) == want_installed))
}

async fn sizes_of(conn: &Connection, ids: &[String]) -> Result<HashMap<String, u64>, SourceError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let out = run_tx(conn, "GetDetails", &(ids.to_vec(),), &mut no_progress).await?;
    Ok(out.sizes.into_iter().collect())
}

/// What installing `name` would download, by a simulated install that changes nothing.
/// Refuses an install that would remove other packages.
async fn simulated_download(conn: &Connection, name: &str) -> Result<u64, SourceError> {
    let filter = F_NEWEST | F_ARCH | F_NOT_SOURCE;
    let target = match find_package(conn, name, filter, false).await? {
        Some(p) => p,
        None => {
            return Err(match find_package(conn, name, filter, true).await? {
                Some(_) => SourceError::Other("That app is already installed.".into()),
                None => SourceError::NotFound,
            });
        }
    };
    // A simulation changes nothing: it lists what an install would add.
    let sim = run_tx(
        conn,
        "InstallPackages",
        &(TF_SIMULATE | TF_ONLY_TRUSTED, vec![target.id.as_str()]),
        &mut no_progress,
    )
    .await?;
    if sim.packages.iter().any(|p| p.info == INFO_REMOVING) {
        return Err(SourceError::Other(
            "Installing that would remove other apps, so it wasn't offered.".into(),
        ));
    }
    let mut ids: Vec<String> = vec![target.id.clone()];
    for p in &sim.packages {
        if matches!(p.info, INFO_INSTALLING | INFO_UPDATING | INFO_INSTALL) && !ids.contains(&p.id)
        {
            ids.push(p.id.clone());
        }
    }
    let sizes = sizes_of(conn, &ids).await?;
    let download_size = ids.iter().map(|i| sizes.get(i).copied().unwrap_or(0)).sum();
    Ok(download_size)
}

impl SourceBackend for PackageKitBackend {
    fn source(&self) -> Source {
        Source::Apt
    }

    /// From the catalogue files alone: PackageKit isn't asked.
    fn details(&self, ids: &[String]) -> Result<Vec<Details>, SourceError> {
        let mut found: Vec<Option<Details>> = vec![None; ids.len()];
        let has_data = each_listing(&self.cfg, |l| {
            let d = match l {
                Listing::Dep11 { doc, origin, media } => {
                    if !pkg_line(doc).is_some_and(|p| ids.iter().any(|id| id == p)) {
                        return;
                    }
                    details_from_dep11(doc, origin, media, &self.cfg)
                }
                Listing::Xml { chunk, icon_dir } => {
                    if !ids.iter().any(|id| chunk.contains(id.as_str())) {
                        return;
                    }
                    parse_details(chunk, icon_dir, Source::Apt)
                }
            };
            if let Some(d) = d
                && let Some(i) = ids.iter().position(|id| *id == d.entry.app.id)
            {
                found[i].get_or_insert(d);
            }
        });
        if !has_data {
            return Err(unavailable());
        }
        Ok(found.into_iter().flatten().collect())
    }

    /// PackageKit refreshes its own package lists on a timer, and a manual refresh would
    /// open a password window. All this checks is that PackageKit is there.
    fn refresh(&self) -> Result<(), SourceError> {
        block(async {
            let conn = connect(&self.cfg).await?;
            conn.call_method(
                Some(DEST),
                MANAGER_PATH,
                Some(MANAGER_IFACE),
                "CreateTransaction",
                &(),
            )
            .await
            .map(|_| ())
            .map_err(map_zbus)
        })
    }

    fn search(&self, query: &str, limit: usize) -> Result<Vec<AppEntry>, SourceError> {
        let with_appstream = has_catalogue_files(&self.cfg);
        block(async {
            let conn = connect(&self.cfg).await?;
            let mut filter = F_NEWEST | F_ARCH | F_NOT_SOURCE;
            if !with_appstream {
                // no AppStream data on this system: PackageKit's own idea of an app
                filter |= F_GUI;
            }
            let mut found: Vec<Pkg> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for method in ["SearchNames", "SearchDetails"] {
                let out = run_tx(&conn, method, &(filter, vec![query]), &mut no_progress).await?;
                for p in out.packages {
                    if found.len() < CANDIDATES_MAX
                        && AppRef::parse(Source::Apt, p.name()).is_ok()
                        && seen.insert(p.name().to_string())
                    {
                        found.push(p);
                    }
                }
            }
            let wanted: HashSet<String> = found.iter().map(|p| p.name().to_string()).collect();
            let cat = load_catalogue(&self.cfg, Some(&wanted));
            let mut entries: Vec<(AppEntry, String)> = Vec::new();
            for p in &found {
                let entry = if with_appstream {
                    cat.get(p.name()).cloned()
                } else {
                    AppRef::parse(Source::Apt, p.name())
                        .ok()
                        .map(|a| AppEntry::new(a, p.name(), &p.summary))
                };
                if let Some(mut e) = entry {
                    e.version = p.version().to_string();
                    entries.push((e, p.id.clone()));
                }
            }
            // The name matches first, then everything else PackageKit found.
            let plain: Vec<AppEntry> = entries.iter().map(|(e, _)| e.clone()).collect();
            let mut order: Vec<&AppEntry> = search(&plain, query, limit);
            for e in &plain {
                if order.len() < limit && !order.iter().any(|o| o.app == e.app) {
                    order.push(e);
                }
            }
            let mut kept: Vec<AppEntry> = order.into_iter().take(limit).cloned().collect();
            let ids: Vec<String> = kept
                .iter()
                .filter_map(|k| {
                    entries
                        .iter()
                        .find(|(e, _)| e.app == k.app)
                        .map(|(_, id)| id.clone())
                })
                .collect();
            let sizes = sizes_of(&conn, &ids).await.unwrap_or_default();
            for k in &mut kept {
                if let Some((_, id)) = entries.iter().find(|(e, _)| e.app == k.app) {
                    k.download_size = sizes.get(id).copied().unwrap_or(0);
                }
            }
            Ok(kept)
        })
    }

    fn plan(&self, app: &AppRef) -> Result<InstallPlan, SourceError> {
        let name = checked(app)?.to_string();
        let with_appstream = has_catalogue_files(&self.cfg);
        block(async {
            let conn = connect(&self.cfg).await?;
            let mut display = name.clone();
            if with_appstream {
                let wanted: HashSet<String> = [name.clone()].into();
                let cat = load_catalogue(&self.cfg, Some(&wanted));
                display = cat.get(&name).ok_or(SourceError::NotFound)?.name.clone();
            }
            let download_size = simulated_download(&conn, &name).await?;
            Ok(InstallPlan {
                app: app.clone(),
                name: display,
                download_size,
                installed_size: 0,
                permissions: permissions_in_words(&Metadata::Apt),
                answers: answers_in_words(&Metadata::Apt),
                needs_snapd: false,
                steps: vec![
                    "Download the app and what it needs".to_string(),
                    "Install it".to_string(),
                ],
            })
        })
    }

    fn install(&self, app: &AppRef, progress: &mut dyn FnMut(Progress)) -> Result<(), SourceError> {
        let name = checked(app)?.to_string();
        block(async {
            let conn = connect(&self.cfg).await?;
            let filter = F_NEWEST | F_ARCH | F_NOT_SOURCE;
            let target = match find_package(&conn, &name, filter, false).await? {
                Some(p) => p,
                None => {
                    return Err(match find_package(&conn, &name, filter, true).await? {
                        Some(_) => SourceError::Other("That app is already installed.".into()),
                        None => SourceError::NotFound,
                    });
                }
            };
            run_tx(
                &conn,
                "InstallPackages",
                &(TF_ONLY_TRUSTED, vec![target.id.as_str()]),
                progress,
            )
            .await
            .map(|_| ())
        })
    }

    fn uninstall(&self, app: &AppRef) -> Result<(), SourceError> {
        let name = checked(app)?.to_string();
        block(async {
            let conn = connect(&self.cfg).await?;
            let target = find_package(&conn, &name, F_INSTALLED | F_NOT_SOURCE, true)
                .await?
                .ok_or(SourceError::NotFound)?;
            // No dependents and no autoremove: only this app goes.
            run_tx(
                &conn,
                "RemovePackages",
                &(TF_ONLY_TRUSTED, vec![target.id.as_str()], false, false),
                &mut no_progress,
            )
            .await
            .map(|_| ())
        })
    }

    fn installed(&self) -> Result<Vec<InstalledApp>, SourceError> {
        let with_appstream = has_catalogue_files(&self.cfg);
        block(async {
            let conn = connect(&self.cfg).await?;
            let out = run_tx(
                &conn,
                "GetPackages",
                &(F_INSTALLED | F_GUI,),
                &mut no_progress,
            )
            .await?;
            let names: HashSet<String> =
                out.packages.iter().map(|p| p.name().to_string()).collect();
            let cat = load_catalogue(&self.cfg, Some(&names));
            let mut list = Vec::new();
            for p in out.packages {
                let Ok(app) = AppRef::parse(Source::Apt, p.name()) else {
                    continue;
                };
                if with_appstream {
                    if let Some(e) = cat.get(p.name()) {
                        list.push(InstalledApp {
                            app,
                            name: e.name.clone(),
                        });
                    }
                } else {
                    list.push(InstalledApp {
                        app,
                        name: p.name().to_string(),
                    });
                }
            }
            Ok(list)
        })
    }
}
