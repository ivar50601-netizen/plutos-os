//! `pikko models`: choose the screen-reading models and list image-capable ones.

use std::path::Path;

use async_trait::async_trait;
use serde::Deserialize;

pub const IMAGE_MODELS_URL: &str = "https://openrouter.ai/api/v1/models?input_modalities=image";
const MAX_ID_LEN: usize = 200;

/// The settings `pikko models set` can change. There is no on-device
/// vision model in this release; the on-device text model for the text
/// loop (Task 38) is the founder's own install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKey {
    CloudVision,
    /// A text model on an OpenAI-compatible server on this device, which
    /// reads the screen's outline with "This device only" on.
    LocalAgent,
}

impl ModelKey {
    pub fn name(self) -> &'static str {
        match self {
            ModelKey::CloudVision => "cloud_vision_model",
            ModelKey::LocalAgent => "local_agent_model",
        }
    }
}

/// Turns the name typed after `pikko models set` into a key, or says why not.
pub fn parse_key(name: &str) -> Result<ModelKey, String> {
    match name {
        "cloud_vision_model" => Ok(ModelKey::CloudVision),
        "local_agent_model" => Ok(ModelKey::LocalAgent),
        "local_vision_model" => Err(
            "There's no on-device model for pictures yet. For the on-device text model, use: pikko models set local_agent_model <id>"
                .into(),
        ),
        _ => Err(
            "I only know cloud_vision_model and local_agent_model. Try: pikko models set cloud_vision_model <id>"
                .into(),
        ),
    }
}

/// `~/.config/pikko/models.toml`.
pub fn default_models_file() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| std::path::PathBuf::from(h).join(".config/pikko/models.toml"))
}

/// What `models.toml` holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelsFile {
    pub cloud_vision_model: Option<String>,
    pub local_vision_model: Option<String>,
    pub local_agent_model: Option<String>,
}

fn parse_text(file: &Path, text: &str) -> Result<toml::Table, String> {
    text.parse::<toml::Table>().map_err(|_| {
        format!(
            "I couldn't read {} because it isn't valid. Fix or delete it, then try again.",
            file.display()
        )
    })
}

/// A missing file is empty settings; a damaged one is an error in words.
pub fn read_models(file: &Path) -> Result<ModelsFile, String> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ModelsFile::default()),
        Err(_) => return Err(format!("I couldn't open {}.", file.display())),
    };
    let table = parse_text(file, &text)?;
    let get = |k: &str| {
        table
            .get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Ok(ModelsFile {
        cloud_vision_model: get("cloud_vision_model"),
        local_vision_model: get("local_vision_model"),
        local_agent_model: get("local_agent_model"),
    })
}

/// Sets one model, keeping every other line (comments included) as it was.
pub fn set_model(file: &Path, key: ModelKey, id: &str) -> Result<(), String> {
    if id.is_empty() || id.chars().any(char::is_whitespace) || id.chars().any(char::is_control) {
        return Err("A model id has no spaces in it, for example: openai/gpt-4o-mini".into());
    }
    if id.chars().count() > MAX_ID_LEN {
        return Err(format!(
            "That model id is too long (the limit is {MAX_ID_LEN} characters)."
        ));
    }
    let existing = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Err(format!("I couldn't open {}.", file.display())),
    };
    parse_text(file, &existing)?;
    let name = key.name();
    let new_line = format!("{name} = {}", toml::Value::String(id.to_string()));
    // Only the top of the file, above the first [section], holds the keys
    // `read_models` reads; the same name further down is another setting.
    let is_header = |line: &str| line.trim_start().starts_with('[');
    let mut replaced = false;
    let mut in_top = true;
    let mut out = String::new();
    for line in existing.split_inclusive('\n') {
        if is_header(line) {
            if in_top && !replaced {
                out.push_str(&new_line);
                out.push('\n');
                replaced = true;
            }
            in_top = false;
        }
        let t = line.trim_start();
        let is_key = in_top
            && t.strip_prefix(name)
                .is_some_and(|rest| rest.trim_start().starts_with('='));
        if is_key && !replaced {
            out.push_str(&new_line);
            out.push('\n');
            replaced = true;
        } else if !is_key {
            if in_top && !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(line);
        }
    }
    if !replaced {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&new_line);
        out.push('\n');
    }
    // Whatever the layout, never say Okay for a key that isn't read back.
    let top_level = parse_text(file, &out)?
        .get(name)
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if top_level.as_deref() != Some(id) {
        return Err(format!(
            "I couldn't find a safe place for that in {}. Add the line {new_line} above any [section] yourself.",
            file.display()
        ));
    }
    write_atomic(file, out.as_bytes()).map_err(|_| format!("I couldn't save {}.", file.display()))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let _ = std::fs::remove_file(&tmp);
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// The one network read this command makes, so tests can stand in for it.
#[async_trait]
pub trait HttpGet: Send + Sync {
    async fn get(&self, url: &str) -> Result<String, String>;
}

/// Plain HTTPS GET, no cookies and no identifiers.
pub struct ReqwestGet;

#[async_trait]
impl HttpGet for ReqwestGet {
    async fn get(&self, url: &str) -> Result<String, String> {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("status {}", resp.status()));
        }
        resp.text().await.map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageModel {
    pub id: String,
    pub name: String,
    /// Price per prompt token in US dollars, as OpenRouter writes it.
    pub prompt_price: String,
}

#[derive(Deserialize)]
struct ListReply {
    data: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    pricing: Option<Pricing>,
}

#[derive(Deserialize)]
struct Pricing {
    #[serde(default)]
    prompt: Option<String>,
}

/// Image-capable models from OpenRouter. Only asked with a key; any failure is an empty list.
pub async fn list_image_models(client: &dyn HttpGet, key_present: bool) -> Vec<ImageModel> {
    if !key_present {
        return Vec::new();
    }
    let Ok(body) = client.get(IMAGE_MODELS_URL).await else {
        return Vec::new();
    };
    let Ok(reply) = serde_json::from_str::<ListReply>(&body) else {
        return Vec::new();
    };
    reply
        .data
        .into_iter()
        .map(|e| ImageModel {
            name: if e.name.is_empty() {
                e.id.clone()
            } else {
                e.name
            },
            prompt_price: e.pricing.and_then(|p| p.prompt).unwrap_or_default(),
            id: e.id,
        })
        .collect()
}
