use std::sync::Mutex;

use async_trait::async_trait;
use pikko_agent::models_cmd::{
    HttpGet, ModelKey, list_image_models, parse_key, read_models, set_model,
};

struct Fake {
    urls: Mutex<Vec<String>>,
    reply: Result<String, String>,
}

impl Fake {
    fn new(reply: Result<String, String>) -> Self {
        Fake {
            urls: Mutex::new(vec![]),
            reply,
        }
    }
}

#[async_trait]
impl HttpGet for Fake {
    async fn get(&self, url: &str) -> Result<String, String> {
        self.urls.lock().unwrap().push(url.to_string());
        self.reply.clone()
    }
}

fn file(body: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("models.toml");
    std::fs::write(&p, body).unwrap();
    (d, p)
}

#[test]
fn set_model_writes_and_keeps_other_keys() {
    let (_d, p) = file(
        "# my models\nother = \"x\"\ncloud_vision_model = \"old/one\"\nlocal_vision_model = \"keep/me\"\n",
    );
    set_model(&p, ModelKey::CloudVision, "test/new-vision").unwrap();
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains("# my models"), "{text}");
    assert!(text.contains("other = \"x\""), "{text}");
    assert!(text.contains("local_vision_model = \"keep/me\""), "{text}");
    let m = read_models(&p).unwrap();
    assert_eq!(m.cloud_vision_model.as_deref(), Some("test/new-vision"));
    assert_eq!(m.local_vision_model.as_deref(), Some("keep/me"));
}

#[test]
fn set_model_creates_a_missing_file() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("sub/models.toml");
    set_model(&p, ModelKey::CloudVision, "a/b").unwrap();
    assert_eq!(
        read_models(&p).unwrap().cloud_vision_model.as_deref(),
        Some("a/b")
    );
}

#[test]
fn set_model_rejects_whitespace_id() {
    let (_d, p) = file("");
    assert!(set_model(&p, ModelKey::CloudVision, "bad id").is_err());
    assert!(set_model(&p, ModelKey::CloudVision, "bad\nid").is_err());
    assert!(set_model(&p, ModelKey::CloudVision, "").is_err());
    assert!(set_model(&p, ModelKey::CloudVision, &"a".repeat(201)).is_err());
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "");
}

#[test]
fn malformed_models_file_is_an_error_in_words() {
    let (_d, p) = file("cloud_vision_model = = oops\n");
    let e = read_models(&p).unwrap_err();
    assert!(e.contains("models.toml"), "{e}");
    assert!(set_model(&p, ModelKey::CloudVision, "a/b").is_err());
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        "cloud_vision_model = = oops\n"
    );
}

#[tokio::test]
async fn list_uses_the_image_modalities_filter_url() {
    let body = r#"{"data":[{"id":"a/vis","name":"Vis","pricing":{"prompt":"0.000002"}}]}"#;
    let f = Fake::new(Ok(body.into()));
    let l = list_image_models(&f, true).await;
    assert_eq!(
        f.urls.lock().unwrap().as_slice(),
        ["https://openrouter.ai/api/v1/models?input_modalities=image"]
    );
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].id, "a/vis");
    assert_eq!(l[0].name, "Vis");
    assert_eq!(l[0].prompt_price, "0.000002");
}

#[tokio::test]
async fn list_not_called_without_a_key() {
    let f = Fake::new(Ok("{}".into()));
    assert!(list_image_models(&f, false).await.is_empty());
    assert!(f.urls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn list_failure_is_empty_not_an_error() {
    assert!(
        list_image_models(&Fake::new(Err("down".into())), true)
            .await
            .is_empty()
    );
    assert!(
        list_image_models(&Fake::new(Ok("not json".into())), true)
            .await
            .is_empty()
    );
}

#[test]
fn local_vision_model_is_refused_in_words_and_an_existing_line_is_kept() {
    let (_d, p) = file("local_vision_model = \"keep/me\"\n");
    let e = parse_key("local_vision_model").unwrap_err();
    assert_eq!(
        e,
        "There's no on-device model for pictures yet. For the on-device text model, use: pikko models set local_agent_model <id>"
    );
    assert_eq!(
        std::fs::read_to_string(&p).unwrap(),
        "local_vision_model = \"keep/me\"\n"
    );
    set_model(&p, ModelKey::CloudVision, "a/b").unwrap();
    assert!(
        std::fs::read_to_string(&p)
            .unwrap()
            .contains("local_vision_model = \"keep/me\"")
    );
}

#[test]
fn unknown_key_is_refused_naming_cloud_vision_model() {
    let e = parse_key("favourite_colour").unwrap_err();
    assert!(e.contains("cloud_vision_model"), "{e}");
    assert!(parse_key("cloud_vision_model").is_ok());
}

#[test]
fn a_new_key_goes_above_the_first_section() {
    let (_d, p) = file("other = \"x\"\n\n[notes]\nwhy = \"because\"\n");
    set_model(&p, ModelKey::CloudVision, "test/new-vision").unwrap();
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(
        text.find("cloud_vision_model").unwrap() < text.find("[notes]").unwrap(),
        "{text}"
    );
    assert!(text.contains("[notes]\nwhy = \"because\"\n"), "{text}");
    // It is read back, which the old placement never was.
    let m = read_models(&p).unwrap();
    assert_eq!(m.cloud_vision_model.as_deref(), Some("test/new-vision"));
}

#[test]
fn a_file_that_starts_with_a_section_still_gets_a_top_level_key() {
    let (_d, p) = file("[notes]\nwhy = \"because\"\n");
    set_model(&p, ModelKey::LocalAgent, "llama3").unwrap();
    let m = read_models(&p).unwrap();
    assert_eq!(m.local_agent_model.as_deref(), Some("llama3"));
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains("[notes]\nwhy = \"because\"\n"), "{text}");
}

#[test]
fn the_same_name_inside_a_section_is_not_the_top_level_key() {
    let (_d, p) = file("[notes]\ncloud_vision_model = \"not/this\"\n");
    set_model(&p, ModelKey::CloudVision, "test/new-vision").unwrap();
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains("cloud_vision_model = \"not/this\""), "{text}");
    let m = read_models(&p).unwrap();
    assert_eq!(m.cloud_vision_model.as_deref(), Some("test/new-vision"));
}
