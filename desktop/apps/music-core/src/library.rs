use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag};
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, params};

/// What a search finds: everything for an empty query (`?1`), else each song whose
/// title, artist or album holds the folded query (`?2`).
const MATCHES: &str = "(?1='' OR instr(fold(title), ?2) > 0 OR instr(fold(artist), ?2) > 0 OR instr(fold(album), ?2) > 0)";
const EXTS: &[&str] = &["mp3", "flac", "ogg", "opus", "m4a", "wav"];
const MAX_TAG_CHARS: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub id: i64,
    pub rel_path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: Option<u16>,
    pub bpm: Option<u16>,
    pub duration_s: u32,
    pub added_unix: i64,
    pub plays: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub removed: usize,
    /// Symlinks, unreadable directories and non-UTF-8 names.
    pub skipped: usize,
    pub cancelled: bool,
}

#[derive(Clone, Debug)]
pub struct ScanProgress {
    pub seen: usize,
}

pub struct Library {
    db: Connection,
}

/// Strip control characters, trim, and cut to 200 characters.
pub fn clean_tag(s: &str) -> String {
    let no_ctl: String = s.chars().filter(|c| !c.is_control()).collect();
    no_ctl
        .trim()
        .chars()
        .take(MAX_TAG_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

struct Parsed {
    title: String,
    artist: String,
    album: String,
    genre: String,
    language: String,
    year: Option<u16>,
    bpm: Option<u16>,
    duration_s: u32,
}

fn tag_text(tag: &Tag, key: &ItemKey) -> String {
    tag.get_string(key).map(clean_tag).unwrap_or_default()
}

/// Read tags read-only. Any failure falls back to the file name.
fn parse(path: &Path) -> Parsed {
    let stem = path
        .file_stem()
        .map(|s| clean_tag(&s.to_string_lossy()))
        .unwrap_or_default();
    let mut p = Parsed {
        title: stem.clone(),
        artist: String::new(),
        album: String::new(),
        genre: String::new(),
        language: String::new(),
        year: None,
        bpm: None,
        duration_s: 0,
    };
    let Ok(probe) = Probe::open(path) else {
        return p;
    };
    let Ok(file) = probe.read() else { return p };
    p.duration_s = file.properties().duration().as_secs().min(u32::MAX as u64) as u32;
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        let title = tag_text(tag, &ItemKey::TrackTitle);
        if !title.is_empty() {
            p.title = title;
        }
        p.artist = tag_text(tag, &ItemKey::TrackArtist);
        p.album = tag_text(tag, &ItemKey::AlbumTitle);
        p.genre = tag_text(tag, &ItemKey::Genre);
        p.language = tag_text(tag, &ItemKey::Language);
        p.year = tag.year().and_then(|y| u16::try_from(y).ok());
        p.bpm = tag
            .get_string(&ItemKey::IntegerBpm)
            .or_else(|| tag.get_string(&ItemKey::Bpm))
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|b| *b > 0.0 && *b < 1000.0)
            .map(|b| b.round() as u16);
    }
    p
}

fn row_to_track(r: &rusqlite::Row<'_>) -> rusqlite::Result<Track> {
    Ok(Track {
        id: r.get(0)?,
        rel_path: r.get(1)?,
        title: r.get(2)?,
        artist: r.get(3)?,
        album: r.get(4)?,
        genre: r.get(5)?,
        year: r
            .get::<_, Option<i64>>(6)?
            .and_then(|v| u16::try_from(v).ok()),
        bpm: r
            .get::<_, Option<i64>>(7)?
            .and_then(|v| u16::try_from(v).ok()),
        duration_s: r.get::<_, i64>(8)? as u32,
        added_unix: r.get(9)?,
        plays: r.get::<_, i64>(10)? as u32,
    })
}

const COLS: &str =
    "id, rel_path, title, artist, album, genre, year, bpm, duration_s, added_unix, plays";

impl Library {
    /// Open (creating if needed) the index at `db_path`, e.g.
    /// `~/.cache/pikko/music/index.db`. The directory is created.
    pub fn open(db_path: &Path) -> rusqlite::Result<Library> {
        if let Some(dir) = db_path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        Self::init(Connection::open(db_path)?)
    }

    pub fn open_in_memory() -> rusqlite::Result<Library> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(db: Connection) -> rusqlite::Result<Library> {
        // `fold(text)`: lower case for every script, as Rust has it. SQLite's own
        // `lower` and `LIKE` fold A to Z only, so `été` missed `Été`.
        db.create_scalar_function(
            "fold",
            1,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| Ok(ctx.get::<String>(0)?.to_lowercase()),
        )?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS tracks (
                id INTEGER PRIMARY KEY,
                rel_path TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT NOT NULL,
                genre TEXT NOT NULL, language TEXT NOT NULL DEFAULT '',
                year INTEGER, bpm INTEGER,
                duration_s INTEGER NOT NULL DEFAULT 0,
                added_unix INTEGER NOT NULL,
                plays INTEGER NOT NULL DEFAULT 0,
                mtime INTEGER NOT NULL DEFAULT 0,
                size INTEGER NOT NULL DEFAULT 0
            );",
        )?;
        Ok(Library { db })
    }

    /// Insert a track directly (used by tests and importers). Tags are cleaned.
    /// Returns the new id; `t.id` is ignored.
    pub fn insert_track(&self, t: &Track, language: &str) -> rusqlite::Result<i64> {
        self.db.execute(
            "INSERT OR REPLACE INTO tracks (rel_path,title,artist,album,genre,language,year,bpm,duration_s,added_unix,plays)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                t.rel_path, clean_tag(&t.title), clean_tag(&t.artist), clean_tag(&t.album),
                clean_tag(&t.genre), clean_tag(language), t.year, t.bpm,
                t.duration_s, t.added_unix, t.plays
            ],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    /// Walk `root` (never following symlinks), index supported audio files,
    /// and drop entries whose file is gone. Files are only ever opened
    /// read-only. `cancel` is polled between files.
    pub fn scan(
        &self,
        root: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&ScanProgress),
    ) -> ScanReport {
        let mut rep = ScanReport::default();
        let mut seen: HashSet<String> = HashSet::new();
        let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
        let mut count = 0usize;
        let _ = self.db.execute_batch("BEGIN");
        'walk: while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else {
                rep.skipped += 1;
                continue;
            };
            let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                if cancel.load(Ordering::Relaxed) {
                    rep.cancelled = true;
                    break 'walk;
                }
                let Ok(ft) = e.file_type() else {
                    rep.skipped += 1;
                    continue;
                };
                if ft.is_symlink() {
                    rep.skipped += 1;
                    continue;
                }
                let path = e.path();
                if ft.is_dir() {
                    stack.push(path);
                    continue;
                }
                if !ft.is_file() {
                    continue;
                }
                let ext_ok = path
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| EXTS.contains(&x.to_ascii_lowercase().as_str()));
                if !ext_ok {
                    continue;
                }
                let Some(rel) = path.strip_prefix(root).ok().and_then(|r| r.to_str()) else {
                    rep.skipped += 1;
                    continue;
                };
                let rel = rel.replace(std::path::MAIN_SEPARATOR, "/");
                let Ok(md) = fs::symlink_metadata(&path) else {
                    rep.skipped += 1;
                    continue;
                };
                let mtime = md
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let size = md.len() as i64;
                seen.insert(rel.clone());
                count += 1;
                progress(&ScanProgress { seen: count });

                let existing: Option<(i64, i64)> = self
                    .db
                    .query_row(
                        "SELECT mtime, size FROM tracks WHERE rel_path=?1",
                        [&rel],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .ok();
                if existing == Some((mtime, size)) {
                    rep.unchanged += 1;
                    continue;
                }
                let p = parse(&path);
                if existing.is_some() {
                    let _ = self.db.execute(
                        "UPDATE tracks SET title=?2,artist=?3,album=?4,genre=?5,language=?6,year=?7,bpm=?8,
                         duration_s=?9,mtime=?10,size=?11 WHERE rel_path=?1",
                        params![rel, p.title, p.artist, p.album, p.genre, p.language, p.year, p.bpm,
                                p.duration_s, mtime, size],
                    );
                    rep.updated += 1;
                } else {
                    let _ = self.db.execute(
                        "INSERT INTO tracks (rel_path,title,artist,album,genre,language,year,bpm,duration_s,added_unix,mtime,size)
                         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                        params![rel, p.title, p.artist, p.album, p.genre, p.language, p.year, p.bpm,
                                p.duration_s, now_unix(), mtime, size],
                    );
                    rep.added += 1;
                }
            }
        }
        if !rep.cancelled {
            let gone: Vec<String> = self
                .db
                .prepare("SELECT rel_path FROM tracks")
                .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect())
                .unwrap_or_default();
            for rel in gone.into_iter().filter(|r| !seen.contains(r)) {
                if self
                    .db
                    .execute("DELETE FROM tracks WHERE rel_path=?1", [&rel])
                    .is_ok()
                {
                    rep.removed += 1;
                }
            }
        }
        let _ = self.db.execute_batch("COMMIT");
        rep
    }

    /// Case-insensitive substring search over title, artist and album, in
    /// every script (`été` finds `Été`, `песня` finds `Песня`); empty `q`
    /// lists everything. Order is stable: lower-cased title by code point
    /// (digits, then Latin, then other scripts), then id.
    pub fn tracks(&self, q: &str, offset: usize, limit: usize) -> Vec<Track> {
        let q = clean_tag(q);
        let folded = q.to_lowercase();
        let sql = format!(
            "SELECT {COLS} FROM tracks WHERE {MATCHES}
             ORDER BY lower(title), id LIMIT ?3 OFFSET ?4"
        );
        let Ok(mut st) = self.db.prepare(&sql) else {
            return vec![];
        };
        st.query_map(
            params![q, folded, limit as i64, offset as i64],
            row_to_track,
        )
        .map(|it| it.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    /// How many songs [`Library::tracks`] finds for `q` in all, however few it lists.
    pub fn count(&self, q: &str) -> usize {
        let q = clean_tag(q);
        let folded = q.to_lowercase();
        self.db
            .query_row(
                &format!("SELECT count(*) FROM tracks WHERE {MATCHES}"),
                params![q, folded],
                |r| r.get::<_, i64>(0),
            )
            .map_or(0, |n| usize::try_from(n).unwrap_or(0))
    }

    pub fn record_play(&self, id: i64) {
        let _ = self
            .db
            .execute("UPDATE tracks SET plays = plays + 1 WHERE id=?1", [id]);
    }

    pub fn track(&self, id: i64) -> Option<Track> {
        self.db
            .query_row(
                &format!("SELECT {COLS} FROM tracks WHERE id=?1"),
                [id],
                row_to_track,
            )
            .ok()
    }

    /// Every track with its language tag text (for mixes).
    pub(crate) fn all_with_language(&self) -> Vec<(Track, String)> {
        let sql = format!("SELECT {COLS}, language FROM tracks");
        let Ok(mut st) = self.db.prepare(&sql) else {
            return vec![];
        };
        st.query_map([], |r| Ok((row_to_track(r)?, r.get::<_, String>(11)?)))
            .map(|it| it.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
    }
}
