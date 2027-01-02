//! History: the pages visited, in `<profile>/history.sqlite`, on this
//! computer only. One row per address with its count and last visit, which is
//! all the address bar's suggestions need. Clearing it leaves nothing behind
//! in the file (`secure_delete`, then `VACUUM`).

use std::path::Path;

use rusqlite::{Connection, params};

use crate::text::{clean_title, is_web, like_anywhere, rank};

/// How many rows a match reads before ranking them.
const CANDIDATES: usize = 200;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS visits (
    url TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    visits INTEGER NOT NULL DEFAULT 0,
    last_ms INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
PRAGMA user_version = 1;";

/// One address in history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub visits: u32,
    pub last_ms: i64,
}

pub struct History {
    db: Connection,
}

/// Opens a profile database: the person's alone (0600), and deleted rows are
/// overwritten, never left in free pages.
pub(crate) fn open_private(path: &Path, schema: &str) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    db.execute_batch("PRAGMA secure_delete = ON; PRAGMA journal_mode = DELETE;")?;
    db.execute_batch(schema)?;
    Ok(db)
}

/// A row of `url, title, visits, last_ms`.
fn visit_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Visit> {
    Ok(Visit {
        url: r.get(0)?,
        title: r.get(1)?,
        visits: r.get::<_, i64>(2)?.clamp(0, u32::MAX as i64) as u32,
        last_ms: r.get(3)?,
    })
}

impl History {
    pub fn open(path: &Path) -> rusqlite::Result<History> {
        Ok(History {
            db: open_private(path, SCHEMA)?,
        })
    }

    /// Counts a visit. Only web pages (`http`, `https`) are kept; anything
    /// else is ignored. An empty title keeps the one already known.
    pub fn visit(&self, url: &str, title: &str, at_unix_ms: i64) -> rusqlite::Result<()> {
        if !is_web(url) {
            return Ok(());
        }
        self.db.execute(
            "INSERT INTO visits (url, title, visits, last_ms) VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(url) DO UPDATE SET
                 visits = visits + 1,
                 last_ms = max(last_ms, excluded.last_ms),
                 title = CASE WHEN excluded.title <> '' THEN excluded.title ELSE title END",
            params![url, clean_title(title), at_unix_ms],
        )?;
        Ok(())
    }

    /// The pages whose address or title holds `text` (plain text, any case):
    /// a host that starts with it first, then a title word, then the rest; the
    /// most visited first within each.
    pub fn matches(&self, text: &str, limit: usize) -> Vec<Visit> {
        let text = text.trim().to_lowercase();
        if text.is_empty() || limit == 0 {
            return Vec::new();
        }
        let rows = self.db.prepare_cached(
            "SELECT url, title, visits, last_ms FROM visits
             WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\'
             ORDER BY visits DESC, last_ms DESC LIMIT ?2",
        );
        let Ok(mut stmt) = rows else {
            return Vec::new();
        };
        let found = stmt.query_map(params![like_anywhere(&text), CANDIDATES as i64], visit_row);
        let mut out: Vec<Visit> = match found {
            Ok(rows) => rows.filter_map(Result::ok).collect(),
            Err(_) => return Vec::new(),
        };
        // Stable: within a rank, the SQL order (most visited) stays.
        out.sort_by_key(|v| rank(&text, &v.url, &v.title));
        out.truncate(limit);
        out
    }

    /// The addresses visited last, newest first.
    pub fn latest(&self, limit: usize) -> Vec<Visit> {
        let Ok(mut stmt) = self.db.prepare_cached(
            "SELECT url, title, visits, last_ms FROM visits
             ORDER BY last_ms DESC, url LIMIT ?1",
        ) else {
            return Vec::new();
        };
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        match stmt.query_map(params![limit], visit_row) {
            Ok(rows) => rows.filter_map(Result::ok).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Forgets every visit, leaving nothing of them in the file.
    pub fn clear(&self) -> rusqlite::Result<()> {
        self.db.execute_batch("DELETE FROM visits; VACUUM;")
    }
}
