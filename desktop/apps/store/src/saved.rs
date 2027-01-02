//! "Saved for later": the listings a person kept, in one small file of theirs
//! (`~/.local/share/pikko/store-saved.json`). Never sent anywhere.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use pikko_appsrc::{AppEntry, AppRef};

/// The most apps kept.
pub const MAX: usize = 200;
const MAX_BYTES: u64 = 1024 * 1024;
pub(crate) const CANT: &str = "I couldn't save that. Please try again.";

pub struct Saved {
    file: PathBuf,
    /// Newest first.
    list: Vec<AppEntry>,
}

impl Saved {
    /// A missing or unreadable file is an empty list, and an app with an id no
    /// source would accept is left out.
    pub fn read(file: &Path) -> Saved {
        let small = fs::metadata(file).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES);
        let mut list: Vec<AppEntry> = small
            .then(|| fs::read(file).ok())
            .flatten()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        list.retain(|e| AppRef::parse(e.app.source, &e.app.id).is_ok());
        list.truncate(MAX);
        Saved {
            file: file.to_owned(),
            list,
        }
    }

    pub fn list(&self) -> &[AppEntry] {
        &self.list
    }

    pub fn add(&mut self, entry: AppEntry) -> Result<(), String> {
        let mut list = self.without(&entry.app);
        if list.len() >= MAX {
            return Err(format!(
                "You can keep up to {MAX} apps. Take one out first."
            ));
        }
        list.insert(0, entry);
        self.write(list)
    }

    pub fn remove(&mut self, app: &AppRef) -> Result<(), String> {
        self.write(self.without(app))
    }

    fn without(&self, app: &AppRef) -> Vec<AppEntry> {
        self.list
            .iter()
            .filter(|e| e.app != *app)
            .cloned()
            .collect()
    }

    /// Written beside the file and moved over it, so a crash never leaves half
    /// a list. The list in memory changes only once the file has.
    fn write(&mut self, list: Vec<AppEntry>) -> Result<(), String> {
        let put = || -> std::io::Result<()> {
            let dir = self.file.parent().unwrap_or(Path::new("."));
            fs::create_dir_all(dir)?;
            let part = self.file.with_extension("part");
            let mut f = fs::File::create(&part)?;
            f.write_all(&serde_json::to_vec(&list)?)?;
            f.sync_all()?;
            fs::rename(&part, &self.file)
        };
        put().map_err(|_| CANT.to_owned())?;
        self.list = list;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pikko_appsrc::Source;

    fn entry(id: &str) -> AppEntry {
        let app = AppRef::parse(Source::Flatpak, id).unwrap();
        AppEntry::new(app, "Paint box", "Paint")
    }

    #[test]
    fn saved_apps_are_there_the_next_time_newest_first() {
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = std::env::temp_dir().join(format!("store-saved-{id}"));
        let file = dir.join("pikko/store-saved.json");
        let mut s = Saved::read(&file);
        assert!(s.list().is_empty());
        s.add(entry("org.example.One")).unwrap();
        s.add(entry("org.example.Two")).unwrap();
        s.add(entry("org.example.One")).unwrap();
        let ids =
            |s: &Saved| -> Vec<String> { s.list().iter().map(|e| e.app.id.clone()).collect() };
        assert_eq!(ids(&s), ["org.example.One", "org.example.Two"]);
        s.remove(&entry("org.example.One").app).unwrap();
        assert_eq!(ids(&Saved::read(&file)), ["org.example.Two"]);

        // A file someone broke, or put a bad id in, is never trusted.
        let bad = fs::read_to_string(&file)
            .unwrap()
            .replace("org.example.Two", "../../etc");
        fs::write(&file, bad).unwrap();
        assert!(Saved::read(&file).list().is_empty());
        fs::write(&file, "{").unwrap();
        assert!(Saved::read(&file).list().is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
