//! Voice recorder: the recordings in the person's folder, and what is kept between two starts.

mod ogg;

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::files::{display_name, free_text, unique_name, valid_new_name};
use crate::private;

pub use ogg::{Sound, sound};

/// Inside the person's Music folder.
pub const FOLDER: &str = "Recordings";
pub const KEPT_FILE: &str = "recorder.json";

const MAX_KEPT_BYTES: u64 = 64 * 1024;
/// How many files [`Recordings::measure`] opens in one go.
const AT_ONCE: usize = 50;
/// A file without sound that is no longer than this only has its beginnings.
const NOTHING_YET_BYTES: u64 = 4096;
const MAX_MICROPHONES: usize = 32;
const MAX_LABEL_BYTES: usize = 96;

pub const GONE: &str = "That recording isn't there any more. It may have been moved or deleted.";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    microphone: Option<String>,
    /// The files that are being recorded. After a crash they are still here.
    unfinished: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    /// The same until the app closes, whatever the recording is renamed to.
    pub id: u32,
    pub name: String,
    /// Not known until it was measured, and never for sound that isn't Ogg Opus.
    pub ms: Option<u64>,
    /// In seconds since 1970.
    pub made: u64,
    /// A crash cut it short, and the person hasn't said yet what to do with it.
    pub rescued: bool,
    file: OsString,
    size: u64,
    changed: SystemTime,
    measured: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finished {
    Saved(u32),
    /// There was no sound, so there is no file.
    Empty,
    /// The file was moved or deleted while it was recorded.
    Gone,
}

pub struct Recordings {
    folder: PathBuf,
    kept_in: PathBuf,
    kept: Kept,
    list: Vec<Recording>,
    last_id: u32,
    current: Option<OsString>,
}

impl Recordings {
    /// What a crash left is made whole, and is `rescued` in the list.
    pub fn open(folder: PathBuf, kept_in: PathBuf) -> Recordings {
        let json = private::read(&kept_in, MAX_KEPT_BYTES).ok().flatten();
        let mut all = Recordings {
            folder,
            kept: json
                .and_then(|json| serde_json::from_slice(&json).ok())
                .unwrap_or_default(),
            kept_in,
            list: Vec::new(),
            last_id: 0,
            current: None,
        };
        let left = std::mem::take(&mut all.kept.unfinished);
        all.kept.unfinished = left
            .iter()
            .filter(|name| valid_new_name(name).is_ok() && is_recording(OsStr::new(name)))
            .filter(|name| make_whole(&all.folder.join(name)))
            .cloned()
            .collect();
        if all.kept.unfinished != left {
            let _ = all.save();
        }
        all
    }

    pub fn list(&self) -> &[Recording] {
        &self.list
    }

    pub fn path_of(&self, id: u32) -> Option<PathBuf> {
        let r = self.list.iter().find(|r| r.id == id)?;
        Some(self.folder.join(&r.file))
    }

    /// Reads the folder again. Whether the list is another one now.
    pub fn look(&mut self) -> io::Result<bool> {
        let entries = match fs::read_dir(&self.folder) {
            Ok(entries) => Some(entries),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let before = std::mem::take(&mut self.list);
        let known: HashMap<&OsStr, &Recording> =
            before.iter().map(|r| (r.file.as_os_str(), r)).collect();
        for entry in entries.into_iter().flatten().flatten() {
            let file = entry.file_name();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() || !is_recording(&file) || self.current.as_ref() == Some(&file) {
                continue;
            }
            let changed = meta.modified().unwrap_or(UNIX_EPOCH);
            // When it began, or when a copy of it was last changed.
            let made = meta.created().map_or(changed, |c| c.min(changed));
            let old = known.get(file.as_os_str());
            let same = old.filter(|r| r.size == meta.len() && r.changed == changed);
            let id = old.map_or(self.last_id + 1, |r| r.id);
            self.last_id = self.last_id.max(id);
            self.list.push(Recording {
                id,
                name: shown(&file),
                ms: same.and_then(|r| r.ms),
                made: made.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
                rescued: self.kept.unfinished.iter().any(|n| file == n.as_str()),
                size: meta.len(),
                changed,
                measured: same.is_some_and(|r| r.measured),
                file,
            });
        }
        self.list
            .sort_by(|a, b| b.made.cmp(&a.made).then_with(|| b.name.cmp(&a.name)));
        Ok(self.list != before)
    }

    /// Reads how long the next few recordings are, the newest first. Whether there are more.
    pub fn measure(&mut self) -> bool {
        let mut left = self.list.iter_mut().filter(|r| !r.measured);
        for r in left.by_ref().take(AT_ONCE) {
            let file = File::open(self.folder.join(&r.file));
            let sound = file.and_then(|mut f| sound(&mut f)).ok().flatten();
            r.ms = sound.map(|s| s.ms);
            r.measured = true;
        }
        left.next().is_some()
    }

    /// Makes the file for a new recording, with the time it begins as its name.
    pub fn begin(&mut self, now: NaiveDateTime) -> io::Result<File> {
        fs::create_dir_all(&self.folder)?;
        let name = unique_name(
            &format!("Recording {}.ogg", now.format("%Y-%m-%d %H.%M.%S")),
            &|name| fs::symlink_metadata(self.folder.join(name)).is_ok(),
        );
        self.kept.unfinished.push(name.clone());
        // Without this note it is still a file in the folder, only not offered after a crash.
        let _ = self.save();
        let made = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.folder.join(&name));
        if made.is_err() {
            self.settle(OsStr::new(&name));
            return made;
        }
        let _ = File::open(&self.folder).and_then(|folder| folder.sync_all());
        self.current = Some(name.into());
        made
    }

    /// The recording that was begun is over.
    pub fn finish(&mut self) -> Finished {
        let Some(file) = self.current.take() else {
            return Finished::Gone;
        };
        let path = self.folder.join(&file);
        let there = is_plain(&path);
        let has_sound = there && make_whole(&path);
        self.settle(&file);
        let _ = self.look();
        match self.list.iter().find(|r| r.file == file) {
            Some(r) if has_sound => Finished::Saved(r.id),
            _ if there && !has_sound => Finished::Empty,
            _ => Finished::Gone,
        }
    }

    /// Gives a recording another name. Its ending stays, and nothing is ever replaced.
    pub fn rename(&mut self, id: u32, to: &str) -> Result<(), String> {
        let r = self.list.iter_mut().find(|r| r.id == id).ok_or(GONE)?;
        let ending = Path::new(&r.file).extension().unwrap_or_default();
        let ending = format!(".{}", ending.to_string_lossy());
        let to = to.trim();
        let to = to.strip_suffix(&ending).unwrap_or(to);
        let name = format!("{to}{ending}");
        valid_new_name(to)
            .and_then(|()| valid_new_name(&name))
            .map_err(|e| e.words())?;
        if to.starts_with('.') {
            return Err("A name can't start with a dot.".into());
        }
        let old = std::mem::replace(&mut r.file, name.into());
        if old != r.file {
            let new = self.folder.join(&r.file);
            let renamed = if fs::symlink_metadata(&new).is_ok() {
                Err("There is a recording with that name already. Choose another name.")
            } else {
                fs::rename(self.folder.join(&old), &new).map_err(|e| match e.kind() {
                    io::ErrorKind::NotFound => GONE,
                    _ => "The new name couldn't be saved, so it still has the old one.",
                })
            };
            if let Err(why) = renamed {
                r.file = old;
                return Err(why.into());
            }
        }
        r.name = shown(&r.file);
        r.rescued = false;
        self.settle(&old);
        Ok(())
    }

    /// The person keeps what a crash cut short.
    pub fn keep(&mut self, id: u32) -> Result<(), String> {
        let r = self.list.iter_mut().find(|r| r.id == id).ok_or(GONE)?;
        r.rescued = false;
        let file = r.file.clone();
        self.settle(&file);
        Ok(())
    }

    pub fn microphone(&self) -> Option<&str> {
        self.kept.microphone.as_deref()
    }

    pub fn choose_microphone(&mut self, node: &str) -> io::Result<()> {
        self.kept.microphone = Some(node.to_owned());
        self.save()
    }

    fn settle(&mut self, file: &OsStr) {
        let before = self.kept.unfinished.len();
        self.kept.unfinished.retain(|name| file != name.as_str());
        if self.kept.unfinished.len() != before {
            // On a full disk this fails, and it is offered once more at the next start.
            let _ = self.save();
        }
    }

    fn save(&self) -> io::Result<()> {
        private::write(&self.kept_in, &serde_json::to_vec(&self.kept)?)
    }
}

fn is_plain(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

fn is_recording(file: &OsStr) -> bool {
    let ending = Path::new(file).extension().unwrap_or_default();
    ["ogg", "oga", "opus"]
        .iter()
        .any(|e| ending.eq_ignore_ascii_case(e))
        && !file.as_encoded_bytes().starts_with(b".")
}

fn shown(file: &OsStr) -> String {
    display_name(Path::new(file).file_stem().unwrap_or(file))
}

/// Cuts off a half written end, or removes a file without sound. Whether there is any sound.
fn make_whole(path: &Path) -> bool {
    if !is_plain(path) {
        return false;
    }
    let Ok(mut file) = OpenOptions::new().read(true).write(true).open(path) else {
        return false;
    };
    let (Ok(sound), Ok(meta)) = (sound(&mut file), file.metadata()) else {
        return false;
    };
    match sound {
        Some(s) if s.ms > 0 => {
            if meta.len() > s.end && file.set_len(s.end).is_ok() {
                let _ = file.sync_all();
            }
            true
        }
        _ => {
            if meta.len() <= NOTHING_YET_BYTES {
                let _ = fs::remove_file(path);
            }
            false
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Microphone {
    pub id: u32,
    /// PipeWire's name for it, the same each time it is connected.
    pub node: String,
    pub name: String,
    /// The one chosen in Settings.
    pub default: bool,
}

/// The microphones in what `pw-dump` says. `None` when that can't be read.
pub fn microphones(dump: &str) -> Option<Vec<Microphone>> {
    let objects: Vec<Value> = serde_json::from_str(dump).ok()?;
    let default = objects.iter().find_map(default_microphone);
    let nodes = objects.iter().filter_map(|o| {
        let props = &o["info"]["props"];
        if o["type"] != "PipeWire:Interface:Node" || props["media.class"] != "Audio/Source" {
            return None;
        }
        let text = |key: &str| props[key].as_str().filter(|t| !t.trim().is_empty());
        let node = text("node.name")?;
        let name = text("node.description")
            .or_else(|| text("node.nick"))
            .unwrap_or(node);
        Some(Microphone {
            id: o["id"].as_u64()?.try_into().ok()?,
            node: node.to_owned(),
            name: free_text(&display_name(OsStr::new(name.trim())), MAX_LABEL_BYTES),
            default: default.as_deref() == Some(node),
        })
    });
    Some(nodes.take(MAX_MICROPHONES).collect())
}

fn default_microphone(object: &Value) -> Option<String> {
    if object["props"]["metadata.name"] != "default" {
        return None;
    }
    let entries = object["metadata"].as_array()?;
    let entry = entries
        .iter()
        .find(|e| e["key"] == "default.audio.source")?;
    let value = match &entry["value"] {
        Value::String(json) => serde_json::from_str(json).ok()?,
        value => value.clone(),
    };
    Some(value["name"].as_str()?.to_owned())
}

/// The one to record with: what the person chose while it is connected, or else the computer's.
pub fn pick<'a>(all: &'a [Microphone], chosen: Option<&str>) -> Option<&'a Microphone> {
    all.iter()
        .find(|m| chosen == Some(m.node.as_str()))
        .or_else(|| all.iter().find(|m| m.default))
        .or_else(|| all.first())
}
