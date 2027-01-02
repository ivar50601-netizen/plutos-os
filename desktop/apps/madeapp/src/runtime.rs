//! An app's data: `<key>.json` files in its `data/` folder, and nothing else.
//!
//! A key is `^[a-z0-9_-]{1,40}$` (so never a path), a value is at most
//! 256 KB of JSON, and an app has at most 200 keys. A symlink in `data/` is
//! never followed: reads refuse it, listings skip it, and a write replaces it
//! with a real file instead of writing through it. Writes go to a temporary
//! file first and are renamed into place.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

/// The most bytes of JSON one value may take.
pub const MAX_VALUE_BYTES: usize = 256 * 1024;
/// The most keys one app may have.
pub const MAX_KEYS: usize = 200;

const SUFFIX: &str = ".json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataError {
    BadKey,
    TooBig,
    TooManyKeys,
    /// `data/` is not a plain folder (a link, or something else).
    Unsafe,
    Io,
}

impl DataError {
    /// Plain words for the page's reply.
    pub fn words(self) -> &'static str {
        match self {
            DataError::BadKey => {
                "A name here is 1 to 40 lowercase letters, digits, dashes or underscores."
            }
            DataError::TooBig => "That is more than an app can keep in one place (256 KB).",
            DataError::TooManyKeys => "This app already keeps as many things as it can (200).",
            DataError::Unsafe => "This app's data folder isn't safe to use.",
            DataError::Io => "I couldn't reach this app's data just now.",
        }
    }
}

impl std::fmt::Display for DataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.words())
    }
}

impl std::error::Error for DataError {}

/// True for `^[a-z0-9_-]{1,40}$`.
pub fn valid_key(key: &str) -> bool {
    (1..=40).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// One app's `data/` folder.
#[derive(Debug, Clone)]
pub struct DataDir {
    dir: PathBuf,
}

impl DataDir {
    pub fn new(dir: PathBuf) -> DataDir {
        DataDir { dir }
    }

    fn file(&self, key: &str) -> Result<PathBuf, DataError> {
        if valid_key(key) {
            Ok(self.dir.join(format!("{key}{SUFFIX}")))
        } else {
            Err(DataError::BadKey)
        }
    }

    /// The folder must be a real folder, not a link to somewhere else.
    fn check_dir(&self) -> Result<(), DataError> {
        match fs::symlink_metadata(&self.dir) {
            Ok(m) if m.is_dir() => Ok(()),
            Ok(_) => Err(DataError::Unsafe),
            Err(_) => Err(DataError::Io),
        }
    }

    /// The value kept under `key`, or `None` when there is none.
    pub fn get(&self, key: &str) -> Result<Option<Value>, DataError> {
        let path = self.file(key)?;
        self.check_dir()?;
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return Err(DataError::Unsafe),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(DataError::Io),
        }
        let text = read_capped(&path)?;
        // A file that no longer parses is treated as not there rather than
        // handing the page half of something.
        Ok(serde_json::from_slice(&text).ok())
    }

    /// Keeps `value` under `key`, replacing what was there.
    pub fn set(&self, key: &str, value: &Value) -> Result<(), DataError> {
        let path = self.file(key)?;
        let bytes = serde_json::to_vec(value).map_err(|_| DataError::Io)?;
        if bytes.len() > MAX_VALUE_BYTES {
            return Err(DataError::TooBig);
        }
        self.check_dir()?;
        let existing = self.keys()?;
        if existing.len() >= MAX_KEYS && !existing.iter().any(|k| k == key) {
            return Err(DataError::TooManyKeys);
        }
        let tmp = self.dir.join(format!(
            ".tmp-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let written = (|| -> std::io::Result<()> {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            // `rename` replaces a link at `path` itself; it never writes through it.
            fs::rename(&tmp, &path)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
            return Err(DataError::Io);
        }
        Ok(())
    }

    /// Every key, sorted. Links, folders and odd names are not keys.
    pub fn keys(&self) -> Result<Vec<String>, DataError> {
        self.check_dir()?;
        let rd = fs::read_dir(&self.dir).map_err(|_| DataError::Io)?;
        let mut keys: Vec<String> = rd
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let key = name.strip_suffix(SUFFIX)?;
                valid_key(key).then(|| key.to_owned())
            })
            .collect();
        keys.sort_unstable();
        Ok(keys)
    }
}

/// Reads a file we wrote, refusing one that has grown past the value limit.
fn read_capped(path: &Path) -> Result<Vec<u8>, DataError> {
    let len = fs::metadata(path).map_err(|_| DataError::Io)?.len();
    if len > MAX_VALUE_BYTES as u64 {
        return Err(DataError::TooBig);
    }
    fs::read(path).map_err(|_| DataError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn data() -> (tempfile::TempDir, DataDir) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("data");
        fs::create_dir(&dir).unwrap();
        (tmp, DataDir::new(dir))
    }

    #[test]
    fn keys_allow_lowercase_digits_dash_and_underscore() {
        for key in ["a", "todo-list", "list_2", "0", &"a".repeat(40)] {
            assert!(valid_key(key), "{key}");
        }
    }

    #[test]
    fn keys_refuse_everything_else() {
        let too_long = "a".repeat(41);
        for key in [
            "", "A", "Todo", "a b", "a.b", "a/b", "..", "a\\b", "é", "a\0b", &too_long,
        ] {
            assert!(!valid_key(key), "{key:?}");
        }
    }

    #[test]
    fn a_bad_key_is_refused_by_get_and_set() {
        let (_tmp, d) = data();
        assert_eq!(d.get("../x"), Err(DataError::BadKey));
        assert_eq!(d.set("../x", &json!(1)), Err(DataError::BadKey));
    }

    #[test]
    fn saves_reads_replaces_and_lists_values() {
        let (_tmp, d) = data();
        assert_eq!(d.get("a").unwrap(), None);
        d.set("b", &json!({"n": 1})).unwrap();
        d.set("a", &json!([1, 2])).unwrap();
        assert_eq!(d.get("b").unwrap(), Some(json!({"n": 1})));
        d.set("b", &json!("new")).unwrap();
        assert_eq!(d.get("b").unwrap(), Some(json!("new")));
        assert_eq!(d.keys().unwrap(), vec!["a", "b"]);
    }

    #[test]
    fn a_write_leaves_no_temporary_file_behind() {
        let (tmp, d) = data();
        d.set("a", &json!(1)).unwrap();
        let names: Vec<_> = fs::read_dir(tmp.path().join("data"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec!["a.json"]);
    }

    #[test]
    fn listing_skips_odd_names_and_folders() {
        let (tmp, d) = data();
        let dir = tmp.path().join("data");
        d.set("ok", &json!(1)).unwrap();
        fs::write(dir.join("Bad.json"), "1").unwrap();
        fs::write(dir.join("note.txt"), "1").unwrap();
        fs::create_dir(dir.join("sub.json")).unwrap();
        assert_eq!(d.keys().unwrap(), vec!["ok"]);
    }

    #[test]
    fn a_file_that_does_not_parse_reads_as_missing() {
        let (tmp, d) = data();
        fs::write(tmp.path().join("data/a.json"), "{ not json").unwrap();
        assert_eq!(d.get("a").unwrap(), None);
    }

    #[test]
    fn a_value_over_the_limit_is_too_big_and_one_at_it_is_kept() {
        let (_tmp, d) = data();
        // A JSON string takes its length plus two quotes.
        let fits = Value::String("x".repeat(MAX_VALUE_BYTES - 2));
        d.set("fits", &fits).unwrap();
        assert_eq!(d.get("fits").unwrap(), Some(fits));
        let big = Value::String("x".repeat(MAX_VALUE_BYTES - 1));
        assert_eq!(d.set("big", &big), Err(DataError::TooBig));
        assert_eq!(d.get("big").unwrap(), None);
    }

    #[test]
    fn a_file_grown_past_the_limit_is_refused_on_read() {
        let (tmp, d) = data();
        fs::write(
            tmp.path().join("data/a.json"),
            vec![b' '; MAX_VALUE_BYTES + 1],
        )
        .unwrap();
        assert_eq!(d.get("a"), Err(DataError::TooBig));
    }

    #[test]
    fn a_new_key_past_the_limit_is_refused_but_an_old_one_can_change() {
        let (_tmp, d) = data();
        for i in 0..MAX_KEYS {
            d.set(&format!("k{i}"), &json!(i)).unwrap();
        }
        assert_eq!(d.set("one-more", &json!(1)), Err(DataError::TooManyKeys));
        d.set("k0", &json!("changed")).unwrap();
        assert_eq!(d.get("k0").unwrap(), Some(json!("changed")));
        assert_eq!(d.keys().unwrap().len(), MAX_KEYS);
    }

    #[test]
    fn a_missing_folder_is_an_io_error() {
        let tmp = tempfile::tempdir().unwrap();
        let d = DataDir::new(tmp.path().join("nope"));
        assert_eq!(d.get("a"), Err(DataError::Io));
        assert_eq!(d.set("a", &json!(1)), Err(DataError::Io));
        assert_eq!(d.keys(), Err(DataError::Io));
    }

    #[test]
    fn a_plain_file_in_place_of_the_folder_is_unsafe() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("data");
        fs::write(&path, "x").unwrap();
        let d = DataDir::new(path);
        assert_eq!(d.get("a"), Err(DataError::Unsafe));
        assert_eq!(d.set("a", &json!(1)), Err(DataError::Unsafe));
        assert_eq!(d.keys(), Err(DataError::Unsafe));
    }

    #[cfg(unix)]
    mod links {
        use super::*;
        use std::os::unix::fs::symlink;

        #[test]
        fn a_link_in_place_of_the_folder_is_never_followed() {
            let tmp = tempfile::tempdir().unwrap();
            let elsewhere = tmp.path().join("elsewhere");
            fs::create_dir(&elsewhere).unwrap();
            fs::write(elsewhere.join("a.json"), "1").unwrap();
            let link = tmp.path().join("data");
            symlink(&elsewhere, &link).unwrap();
            let d = DataDir::new(link);
            assert_eq!(d.get("a"), Err(DataError::Unsafe));
            assert_eq!(d.set("b", &json!(1)), Err(DataError::Unsafe));
            assert_eq!(d.keys(), Err(DataError::Unsafe));
            assert!(!elsewhere.join("b.json").exists());
        }

        #[test]
        fn a_link_in_place_of_a_file_is_not_read_or_listed() {
            let (tmp, d) = data();
            let secret = tmp.path().join("secret.json");
            fs::write(&secret, "\"secret\"").unwrap();
            symlink(&secret, tmp.path().join("data/a.json")).unwrap();
            assert_eq!(d.get("a"), Err(DataError::Unsafe));
            assert_eq!(d.keys().unwrap(), Vec::<String>::new());
        }

        #[test]
        fn a_write_replaces_a_link_instead_of_writing_through_it() {
            let (tmp, d) = data();
            let target = tmp.path().join("target.json");
            fs::write(&target, "\"untouched\"").unwrap();
            let file = tmp.path().join("data/a.json");
            symlink(&target, &file).unwrap();
            d.set("a", &json!("mine")).unwrap();
            assert_eq!(fs::read_to_string(&target).unwrap(), "\"untouched\"");
            assert!(fs::symlink_metadata(&file).unwrap().is_file());
            assert_eq!(d.get("a").unwrap(), Some(json!("mine")));
        }
    }
}
