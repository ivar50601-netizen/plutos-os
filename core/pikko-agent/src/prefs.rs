//! The assistant's saved choices (`~/.config/pikko/prefs.toml`).

use std::path::{Path, PathBuf};

use pikko_ipc::{AiPref, Formality, NotesCloud, PrefsView, Tone};
use serde::{Deserialize, Serialize};

use crate::text::{clean_plain, has_stripped, write_atomic};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub cloud_model: String,
    pub spend_cap_usd: f64,
    pub tone: Tone,
    pub formality: Formality,
    pub assistant_name: String,
    pub window_sort: bool,
    pub show_me_how: bool,
    pub notes_cloud: NotesCloud,
    pub cloud_folders: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            cloud_model: crate::model::DEFAULT_CLOUD_MODEL.into(),
            spend_cap_usd: 5.0,
            tone: Tone::Brief,
            formality: Formality::Friendly,
            assistant_name: "Plutos".into(),
            window_sort: true,
            show_me_how: false,
            notes_cloud: NotesCloud::Ask,
            cloud_folders: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PrefError {
    #[error("That isn't a model name I can use.")]
    BadModel,
    #[error("The monthly limit must be between $0 and $1000.")]
    BadCap,
    #[error("A name needs 1 to 24 plain characters.")]
    BadName,
    #[error("That folder must be a full path to a folder that exists.")]
    BadFolder,
}

fn cap_ok(c: f64) -> bool {
    c.is_finite() && (0.0..=1000.0).contains(&c)
}

fn model_ok(id: &str) -> bool {
    !crate::model::is_router_alias(id)
        && (1..=80).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

fn name_ok(name: &str) -> bool {
    let n = name.chars().count();
    (1..=24).contains(&n) && !has_stripped(name)
}

impl Prefs {
    /// Reads the file. A missing file means defaults. An unreadable or damaged
    /// one also gives defaults, plus a plain-words note for the caller to show.
    pub fn load(path: &Path) -> (Prefs, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match toml::from_str::<Prefs>(&text) {
                Ok(mut p) => {
                    // An older file may still name a router alias.
                    if crate::model::is_router_alias(&p.cloud_model) {
                        p.cloud_model = crate::model::DEFAULT_CLOUD_MODEL.into();
                    }
                    let refused = p.use_only_valid_choices();
                    let note = (!refused.is_empty()).then(|| refused_note(&refused));
                    (p, note)
                }
                Err(_) => (Prefs::default(), Some(keep_damaged(path))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Prefs::default(), None),
            // Not text: damaged too, and worth keeping.
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                (Prefs::default(), Some(keep_damaged(path)))
            }
            Err(_) => (Prefs::default(), Some(CORRUPT_NOTE.into())),
        }
    }

    /// A hand-edited file skips the checks `apply` makes. Each choice `apply`
    /// would refuse goes back to the usual one, and what was put back is named.
    fn use_only_valid_choices(&mut self) -> Vec<&'static str> {
        let usual = Prefs::default();
        let mut refused = Vec::new();
        if !model_ok(&self.cloud_model) {
            self.cloud_model = usual.cloud_model;
            refused.push("the model");
        }
        if !cap_ok(self.spend_cap_usd) {
            self.spend_cap_usd = usual.spend_cap_usd;
            refused.push("the monthly limit");
        }
        let name = self.assistant_name.trim();
        if name_ok(name) {
            self.assistant_name = name.to_string();
        } else {
            self.assistant_name = usual.assistant_name;
            refused.push("the assistant's name");
        }
        let before = self.cloud_folders.len();
        self.cloud_folders.retain(|f| Path::new(f).is_absolute());
        if self.cloud_folders.len() != before {
            refused.push("a folder the cloud may read");
        }
        refused
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        write_atomic(path, text.as_bytes())
    }

    pub fn to_view(&self) -> PrefsView {
        PrefsView {
            cloud_model: self.cloud_model.clone(),
            spend_cap_usd: self.spend_cap_usd,
            tone: self.tone,
            formality: self.formality,
            assistant_name: self.assistant_name.clone(),
            window_sort: self.window_sort,
            show_me_how: self.show_me_how,
            notes_cloud: self.notes_cloud,
            cloud_folders: self.cloud_folders.clone(),
        }
    }
}

/// Copies a file that can't be read to `<name>.damaged` beside it, because the
/// next change in Settings writes a new file over it. The words to show.
fn keep_damaged(path: &Path) -> String {
    let mut name = path.as_os_str().to_owned();
    name.push(".damaged");
    let copy = PathBuf::from(name);
    match std::fs::copy(path, &copy) {
        Ok(_) => format!(
            "{CORRUPT_NOTE} A copy of the damaged file is kept at {}.",
            copy.display()
        ),
        Err(_) => CORRUPT_NOTE.into(),
    }
}

fn refused_note(refused: &[&str]) -> String {
    format!(
        "Some of your saved choices can't be used, so I'm using the usual ones for: {}.",
        refused.join(", ")
    )
}

const CORRUPT_NOTE: &str =
    "I couldn't read your saved assistant choices, so I'm using the usual ones.";

/// `~/.config/pikko/prefs.toml` under the given home folder.
pub fn default_path(home: &Path) -> PathBuf {
    home.join(".config/pikko/prefs.toml")
}

/// Checks one change and applies it. Nothing changes when it is refused.
pub fn apply(p: &mut Prefs, pref: AiPref) -> Result<(), PrefError> {
    match pref {
        AiPref::CloudModel(m) => {
            if !model_ok(&m) {
                return Err(PrefError::BadModel);
            }
            p.cloud_model = m;
        }
        AiPref::SpendCapUsd(c) => {
            if !cap_ok(c) {
                return Err(PrefError::BadCap);
            }
            p.spend_cap_usd = c;
        }
        AiPref::Tone(t) => p.tone = t,
        AiPref::Formality(f) => p.formality = f,
        AiPref::AssistantName(n) => {
            let n = n.trim();
            if !name_ok(n) {
                return Err(PrefError::BadName);
            }
            p.assistant_name = n.to_string();
        }
        AiPref::WindowSort(b) => p.window_sort = b,
        AiPref::ShowMeHow(b) => p.show_me_how = b,
        AiPref::NotesCloud(c) => p.notes_cloud = c,
        AiPref::CloudFolderAdd(f) => {
            let path = Path::new(&f);
            if !path.is_absolute() || !path.is_dir() {
                return Err(PrefError::BadFolder);
            }
            if !p.cloud_folders.contains(&f) {
                p.cloud_folders.push(f);
            }
        }
        AiPref::CloudFolderRemove(f) => p.cloud_folders.retain(|x| *x != f),
    }
    Ok(())
}

/// Added to the model's system prompt.
pub fn style_line(p: &Prefs) -> String {
    let tone = match p.tone {
        Tone::Brief => "Keep answers short.",
        Tone::Chatty => "Feel free to explain in a bit more detail.",
    };
    let form = match p.formality {
        Formality::Friendly => "Be friendly and plain.",
        Formality::Formal => "Be polite and formal.",
    };
    format!(
        "{tone} {form} Your name is {}.",
        clean_plain(&p.assistant_name, 24)
    )
}

/// True only for a path inside a folder the user listed. Paths are resolved
/// first, so `..` and links that lead out of a folder don't count.
/// (Nothing calls this yet.)
pub fn cloud_may_read(p: &Prefs, path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let Ok(real) = path.canonicalize() else {
        return false;
    };
    p.cloud_folders.iter().any(|f| {
        Path::new(f)
            .canonicalize()
            .is_ok_and(|root| real.starts_with(root))
    })
}

/// A monthly limit typed as text (an environment variable): a finite number
/// from 0 to 1000 dollars, as `apply` takes, or nothing.
pub fn parse_cap(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|c| c.is_finite() && (0.0..=1000.0).contains(c))
}

/// A price in dollars for one token, typed as text: a finite number of 0 or
/// more, or nothing.
pub fn parse_fallback_price(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|p| p.is_finite() && *p >= 0.0)
}
