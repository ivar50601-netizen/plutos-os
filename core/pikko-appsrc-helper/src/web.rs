//! The helper's only way online: https GETs with a size, a time and, for
//! everything the store page shows, a host limit; and the local copies of what
//! came back.
//!
//! A request says nothing about the person: no cookies, no ids, no list of
//! apps, and the same User-Agent on every computer.

use pikko_appsrc::picture::{PictureInfo, picture_info};
use pikko_appsrc::{Source, SourceError};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Flathub asks callers to name the program that is asking.
const USER_AGENT: &str =
    "plutos-os-app-store (+https://github.com/plutos-operating-system/plutos-os)";

const JSON_HOSTS: &[&str] = &["flathub.org", "api.snapcraft.io", "odrs.gnome.org"];
const PICTURE: Limits = Limits {
    max_bytes: PICTURE_MAX_BYTES,
    timeout: TIMEOUT,
    gzip: false,
};
const PICTURE_HOSTS: &[&str] = &[
    "dl.flathub.org",
    "dashboard.snapcraft.io",
    "appstream.ubuntu.com",
];
pub const PICTURE_MAX_BYTES: usize = 3 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(8);

/// How much and how long one JSON request may take.
#[derive(Clone, Copy)]
pub struct Limits {
    pub max_bytes: usize,
    pub timeout: Duration,
    /// Ask for it compressed. The size counts unpacked too.
    pub gzip: bool,
}
pub const LIST: Limits = Limits {
    max_bytes: 2 * 1024 * 1024,
    timeout: TIMEOUT,
    gzip: false,
};
/// The star counts of every app: 2 MB in 2026, a quarter of a MB on the way.
pub const RATINGS: Limits = Limits {
    max_bytes: 8 * 1024 * 1024,
    timeout: Duration::from_secs(20),
    gzip: true,
};
/// A copy older than this is not shown, even offline.
const KEEP_SECS: i64 = 30 * 86_400;
/// Kept pictures: over the first, the ones unused longest go, down to the second.
const PICTURES_MAX_TOTAL: u64 = 150 * 1024 * 1024;
const PICTURES_TRIM_TO: u64 = 100 * 1024 * 1024;

pub struct Fetch<'a> {
    pub url: &'a str,
    /// Read at most this many bytes; one byte more is an error.
    pub max_bytes: usize,
    pub timeout: Duration,
    /// Send `Snap-Device-Series: 16` (the store's find endpoint wants it).
    pub store_header: bool,
    /// Send `Accept-Encoding: gzip`, and unpack the answer.
    pub gzip: bool,
    /// The only hosts it may ask, redirects included. `None`: any https host.
    pub hosts: Option<&'static [&'static str]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    Offline,
    TooBig,
    Other,
}

pub type Fetcher = Arc<dyn Fn(&Fetch) -> Result<Vec<u8>, FetchError> + Send + Sync>;

/// The host of an https address. One with a user name, a port or anything else
/// unusual before its path is refused.
pub fn https_host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let plain = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    plain.then_some(host)
}

/// Unpacks a gzip answer, up to `max` bytes; one byte more is an error.
pub fn gunzip(packed: &[u8], max: usize) -> Result<Vec<u8>, FetchError> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(packed)
        .take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| FetchError::Other)?;
    if out.len() > max {
        return Err(FetchError::TooBig);
    }
    Ok(out)
}

/// The real client: https only (redirects included), a few redirects, a hard size cap.
pub fn http_fetch(r: &Fetch) -> Result<Vec<u8>, FetchError> {
    let allowed = |host: Option<&str>| match r.hosts {
        None => true,
        Some(list) => host.is_some_and(|h| list.contains(&h)),
    };
    if !r.url.starts_with("https://") || !allowed(https_host(r.url)) {
        return Err(FetchError::Other);
    }
    let hosts = r.hosts;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| FetchError::Other)?;
    rt.block_on(async {
        let client = reqwest::Client::builder()
            .https_only(true)
            .timeout(r.timeout)
            .redirect(reqwest::redirect::Policy::custom(move |a| {
                let host_ok = match hosts {
                    None => true,
                    Some(list) => a.url().host_str().is_some_and(|h| list.contains(&h)),
                };
                if a.url().scheme() == "https" && host_ok && a.previous().len() < 3 {
                    a.follow()
                } else {
                    a.stop()
                }
            }))
            .user_agent(USER_AGENT)
            .build()
            .map_err(|_| FetchError::Other)?;
        let mut req = client.get(r.url);
        if r.store_header {
            req = req.header("Snap-Device-Series", "16");
        }
        if r.gzip {
            req = req.header("Accept-Encoding", "gzip");
        }
        let mut resp = req.send().await.map_err(|_| FetchError::Offline)?;
        if !resp.status().is_success() {
            return Err(FetchError::Other);
        }
        if resp
            .content_length()
            .is_some_and(|n| n > r.max_bytes as u64)
        {
            return Err(FetchError::TooBig);
        }
        let packed = match resp.headers().get("content-encoding") {
            None => false,
            Some(v) if v == "identity" => false,
            Some(v) if v == "gzip" && r.gzip => true,
            Some(_) => return Err(FetchError::Other),
        };
        let mut buf: Vec<u8> = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| FetchError::Offline)? {
            if buf.len() + chunk.len() > r.max_bytes {
                return Err(FetchError::TooBig);
            }
            buf.extend_from_slice(&chunk);
        }
        if packed {
            return gunzip(&buf, r.max_bytes);
        }
        Ok(buf)
    })
}

pub fn sha_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Writes a whole file or none of it.
pub fn write_whole(file: &Path, bytes: &[u8]) -> Option<()> {
    let dir = file.parent()?;
    std::fs::create_dir_all(dir).ok()?;
    let name = file.file_name()?.to_str()?;
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let done = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done.ok()
}

/// Seconds since 1970.
pub fn now() -> i64 {
    unix(SystemTime::now())
}

fn unix(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn read_limited(file: &Path, max: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .ok()?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= max).then_some(bytes)
}

#[derive(Clone)]
pub struct WebConfig {
    pub fetch: Fetcher,
    pub cache: PathBuf,
    /// No new request starts after this long, so a slow line can't hold the page.
    pub budget: Duration,
}

/// One run's web access.
pub struct Web {
    cfg: WebConfig,
    started: Instant,
    /// Hosts that didn't answer in this run: not asked again.
    down: RefCell<HashSet<String>>,
}

/// An answer, and whether it is an old copy because the service didn't answer.
#[derive(Debug)]
pub struct Answer {
    pub value: Value,
    pub old: bool,
}

/// One JSON request: where, the name of its local copy, and what counts as good.
pub struct Ask<'a> {
    pub source: Source,
    pub url: &'a str,
    pub key: &'a str,
    /// Whether a copy this many seconds old will do without asking again.
    pub fresh: &'a dyn Fn(&Value, i64) -> bool,
    /// Whether the answer has the expected shape. One that hasn't never
    /// replaces a good copy.
    pub good: &'a dyn Fn(&Value) -> bool,
    pub limits: Limits,
}

impl Web {
    pub fn new(cfg: WebConfig) -> Web {
        Web {
            cfg,
            started: Instant::now(),
            down: RefCell::default(),
        }
    }

    fn get(
        &self,
        url: &str,
        limits: Limits,
        hosts: &'static [&'static str],
    ) -> Result<Vec<u8>, FetchError> {
        let host = https_host(url)
            .filter(|h| hosts.contains(h))
            .ok_or(FetchError::Other)?;
        if self.started.elapsed() > self.cfg.budget || self.down.borrow().contains(host) {
            return Err(FetchError::Offline);
        }
        let got = (self.cfg.fetch)(&Fetch {
            url,
            max_bytes: limits.max_bytes,
            timeout: limits.timeout,
            store_header: host == "api.snapcraft.io",
            gzip: limits.gzip,
            hosts: Some(hosts),
        });
        if got == Err(FetchError::Offline) {
            self.down.borrow_mut().insert(host.to_string());
        }
        got
    }

    /// The local copy when it is fresh, else the service, else an old copy.
    pub fn json(&self, ask: &Ask) -> Result<Answer, SourceError> {
        let file = self
            .cfg
            .cache
            .join("lists")
            .join(format!("{}.json", ask.key));
        let copy = self
            .copy_of(&file, ask.limits.max_bytes)
            .filter(|(v, _)| (ask.good)(v));
        if let Some((value, age)) = &copy
            && (ask.fresh)(value, *age)
        {
            return Ok(Answer {
                value: value.clone(),
                old: false,
            });
        }
        let why = match self.get(ask.url, ask.limits, JSON_HOSTS) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(value) if (ask.good)(&value) => {
                    let _ = write_whole(&file, &bytes);
                    return Ok(Answer { value, old: false });
                }
                _ => SourceError::Unavailable(ask.source),
            },
            Err(FetchError::Offline) => SourceError::Offline,
            Err(_) => SourceError::Unavailable(ask.source),
        };
        copy.map(|(value, _)| Answer { value, old: true })
            .ok_or(why)
    }

    fn copy_of(&self, file: &Path, max_bytes: usize) -> Option<(Value, i64)> {
        let written = unix(std::fs::metadata(file).ok()?.modified().ok()?);
        // A clock that went back makes a copy look new for ever: count both ways.
        let age = (now() - written).abs();
        if age > KEEP_SECS {
            return None;
        }
        let bytes = read_limited(file, max_bytes)?;
        Some((serde_json::from_slice(&bytes).ok()?, age))
    }

    /// A picture's local file, fetched when it isn't here yet. Anything that
    /// isn't a still PNG or JPEG of a sensible size is refused.
    pub fn picture(&self, url: &str) -> Result<(PathBuf, PictureInfo), FetchError> {
        let file = self.cfg.cache.join("pictures").join(sha_hex(url));
        if let Some(info) = read_limited(&file, PICTURE_MAX_BYTES).and_then(|b| picture_info(&b)) {
            // Marks it used, for `trim`.
            if let Ok(f) = std::fs::File::options().append(true).open(&file) {
                let _ = f.set_modified(SystemTime::now());
            }
            return Ok((file, info));
        }
        let bytes = self.get(url, PICTURE, PICTURE_HOSTS)?;
        let info = picture_info(&bytes).ok_or(FetchError::Other)?;
        write_whole(&file, &bytes).ok_or(FetchError::Other)?;
        Ok((file, info))
    }

    /// Keeps the folder of pictures from growing for ever.
    pub fn trim(&self) {
        trim_folder(
            &self.cfg.cache.join("pictures"),
            PICTURES_MAX_TOTAL,
            PICTURES_TRIM_TO,
        );
    }
}

/// Over `max` bytes, deletes the files unused longest until `to` is left.
pub fn trim_folder(dir: &Path, max: u64, to: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= max {
        return;
    }
    files.sort();
    for (_, len, path) in files {
        if total <= to {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}
