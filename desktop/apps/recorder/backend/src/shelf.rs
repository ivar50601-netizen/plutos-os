//! The Recordings folder: one Ogg Opus file per recording, named by the
//! person. A recording being made is a hidden `.<name>.ogg.part` file in the
//! same folder; Stop gives it its name, and after a crash [`Shelf::recover`]
//! does.
//!
//! The page names a recording by its name only. A name is checked here
//! before it becomes a file: no `/`, no hidden names, nothing a person
//! couldn't type, and the file must be a plain file in this folder (never a
//! link).

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The file ending of a recording.
pub const EXT: &str = "ogg";
/// The longest name, in characters.
pub const MAX_NAME: usize = 100;
/// What new recordings are called, with a number after.
pub const BASE: &str = "Recording";

const NO_NAME: &str = "Give the recording a name.";
const TOO_LONG: &str = "That name is too long.";
const BAD_NAME: &str = "A name can't start with a dot or have / in it.";
const MISSING: &str = "That recording isn't there any more.";
const NOT_SAVED: &str = "Voice recorder couldn't save that change.";

/// A name the person typed, trimmed, or why it can't be one.
pub fn clean_name(raw: &str) -> Result<String, &'static str> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(NO_NAME);
    }
    if name.chars().count() > MAX_NAME {
        return Err(TOO_LONG);
    }
    if name.starts_with('.')
        || name.contains(['/', '\\'])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(BAD_NAME);
    }
    Ok(name.to_owned())
}

/// One recording, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    /// Its length in whole seconds (0 when it can't be read).
    pub seconds: u32,
    pub bytes: u64,
    /// When it was last changed, in seconds since 1970.
    pub made: u64,
}

pub struct Shelf {
    dir: PathBuf,
    /// Lengths already read, by name, kept while the file's size and time
    /// stay the same.
    lengths: RefCell<HashMap<String, (u64, u64, u32)>>,
}

impl Shelf {
    pub fn new(dir: PathBuf) -> Shelf {
        Shelf {
            dir,
            lengths: RefCell::default(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file_of(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.{EXT}"))
    }

    /// The hidden file a recording called `name` is written to while it is
    /// being made.
    pub fn part_of(&self, name: &str) -> PathBuf {
        self.dir.join(format!(".{name}.{EXT}.part"))
    }

    /// Makes the folder if it is missing.
    pub fn ensure(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)
    }

    /// Whether `name` is taken, by a recording or by one being made.
    fn taken(&self, name: &str) -> bool {
        self.file_of(name).symlink_metadata().is_ok()
            || self.part_of(name).symlink_metadata().is_ok()
    }

    /// "Recording N", one more than the highest N in the folder.
    pub fn next_name(&self) -> String {
        let highest = self
            .names()
            .iter()
            .filter_map(|n| n.strip_prefix(BASE)?.strip_prefix(' ')?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        let mut n = highest.saturating_add(1);
        loop {
            let name = format!("{BASE} {n}");
            if !self.taken(&name) {
                return name;
            }
            n = n.saturating_add(1);
        }
    }

    /// `name`, or `name (2)`, `name (3)`… when it is taken.
    fn free_name(&self, name: &str) -> String {
        if !self.taken(name) {
            return name.to_owned();
        }
        (2..)
            .map(|i| format!("{name} ({i})"))
            .find(|n| !self.taken(n))
            .expect("a free name")
    }

    /// The names of the recordings in the folder, and of those being made.
    fn names(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|f| {
                let f = f
                    .strip_prefix('.')
                    .and_then(|f| f.strip_suffix(".part"))
                    .unwrap_or(&f)
                    .to_owned();
                f.strip_suffix(&format!(".{EXT}")).map(str::to_owned)
            })
            .collect()
    }

    /// A recording's file, when `name` is one: a plain file, never a link.
    pub fn file(&self, name: &str) -> Result<PathBuf, &'static str> {
        if clean_name(name).ok().as_deref() != Some(name) {
            return Err(MISSING);
        }
        let path = self.file_of(name);
        match path.symlink_metadata() {
            Ok(m) if m.is_file() => Ok(path),
            _ => Err(MISSING),
        }
    }

    /// The recordings, newest first.
    pub fn list(&self) -> Vec<Item> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out: Vec<Item> = entries
            .flatten()
            .filter_map(|e| {
                let file = e.file_name().into_string().ok()?;
                let name = file.strip_suffix(&format!(".{EXT}"))?;
                if clean_name(name).ok().as_deref() != Some(name) {
                    return None;
                }
                let meta = e.path().symlink_metadata().ok()?;
                if !meta.is_file() {
                    return None;
                }
                let made = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                Some(Item {
                    name: name.to_owned(),
                    seconds: self.length(name, &e.path(), meta.len(), made),
                    bytes: meta.len(),
                    made,
                })
            })
            .collect();
        out.sort_by(|a, b| b.made.cmp(&a.made).then_with(|| a.name.cmp(&b.name)));
        out
    }

    fn length(&self, name: &str, path: &Path, bytes: u64, made: u64) -> u32 {
        if let Some(&(b, m, s)) = self.lengths.borrow().get(name)
            && (b, m) == (bytes, made)
        {
            return s;
        }
        let s = seconds_of(path);
        self.lengths
            .borrow_mut()
            .insert(name.to_owned(), (bytes, made, s));
        s
    }

    /// Gives the recording being made as `name` its name. When the name was
    /// taken meanwhile, the next free one. An empty file is removed, as
    /// nothing was recorded.
    pub fn finish(&self, name: &str) -> Result<String, &'static str> {
        let part = self.part_of(name);
        match part.symlink_metadata() {
            Ok(m) if m.is_file() && m.len() > 0 => {}
            Ok(_) => {
                let _ = fs::remove_file(&part);
                return Err("Nothing was recorded.");
            }
            Err(_) => return Err("Nothing was recorded."),
        }
        // The part file itself makes `name` look taken.
        let final_name = if self.file_of(name).symlink_metadata().is_ok() {
            self.free_name(name)
        } else {
            name.to_owned()
        };
        fs::rename(&part, self.file_of(&final_name)).map_err(|_| NOT_SAVED)?;
        Ok(final_name)
    }

    /// Recordings a crash left unfinished get their names, as
    /// "<name> (recovered)". Run once when the app starts, before anything
    /// is recorded. Returns the names given, sorted.
    pub fn recover(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for e in entries.flatten() {
            let Ok(file) = e.file_name().into_string() else {
                continue;
            };
            let Some(name) = file
                .strip_prefix('.')
                .and_then(|f| f.strip_suffix(&format!(".{EXT}.part")))
            else {
                continue;
            };
            let Ok(meta) = e.path().symlink_metadata() else {
                continue;
            };
            if !meta.is_file() || clean_name(name).ok().as_deref() != Some(name) {
                continue;
            }
            if meta.len() == 0 {
                let _ = fs::remove_file(e.path());
                continue;
            }
            let base: String = format!("{name} (recovered)");
            let new = self.free_name(&base);
            if fs::rename(e.path(), self.file_of(&new)).is_ok() {
                out.push(new);
            }
        }
        out.sort();
        out
    }

    /// Renames a recording. Returns the name it has now.
    pub fn rename(&self, name: &str, to: &str) -> Result<String, String> {
        let from = self.file(name)?;
        let to = clean_name(to)?;
        if to == name {
            return Ok(to);
        }
        if self.taken(&to) {
            return Err(format!("There's already a recording called {to}."));
        }
        fs::rename(&from, self.file_of(&to)).map_err(|_| NOT_SAVED.to_owned())?;
        self.lengths.borrow_mut().remove(name);
        Ok(to)
    }
}

/// A file's length in whole seconds, 0 when it can't be read. Read as Ogg
/// Opus, the only kind it writes: guessing from the name would take `.ogg`
/// for Vorbis and fail.
pub fn seconds_of(path: &Path) -> u32 {
    use lofty::config::ParseOptions;
    use lofty::file::AudioFile;
    use lofty::ogg::OpusFile;
    fs::File::open(path)
        .ok()
        .and_then(|mut f| OpusFile::read_from(&mut f, ParseOptions::new()).ok())
        .map_or(0, |f| {
            u32::try_from(f.properties().duration().as_secs()).unwrap_or(u32::MAX)
        })
}
