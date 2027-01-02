//! Talking to a local or cloud model through an OpenAI-compatible API.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::computer::{Budget, NoBudget, OpenAiVisionModel, SpendBudget, VisionModel};
use crate::guard::mask_secrets;
use crate::ipc::{Job, SecretString};
use crate::router::Route;
use crate::secrets::SecretStore;
use crate::tool::ToolCall;

pub const DEFAULT_CLOUD_URL: &str = "https://openrouter.ai/api/v1";
/// The one named model cloud requests use unless the person picks another.
/// Never an OpenRouter router alias (`openrouter/auto`): a router chooses the
/// model, and so the company, per request, which the person was not told of.
pub const DEFAULT_CLOUD_MODEL: &str = "anthropic/claude-haiku-4.5";

/// Router aliases pick a model (and provider) per request, so they are never used.
pub fn is_router_alias(name: &str) -> bool {
    name.trim().to_ascii_lowercase().starts_with("openrouter/")
}
pub const DEFAULT_LOCAL_URL: &str = "http://127.0.0.1:11434/v1";
/// Assumed price when a reply doesn't say what it cost: deliberately on the high side.
pub const DEFAULT_FALLBACK_USD_PER_TOKEN: f64 = 0.00001;
pub const OPENROUTER_KEY: &str = "openrouter-api-key";

/// How long saving the cloud key may take by default. Generous: unlocking
/// the keyring may ask the person first.
const CLOUD_KEY_SAVE_TIMEOUT: Duration = Duration::from_secs(120);

/// How saving the cloud key went. Never carries the key or the store's error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySave {
    Saved,
    Failed,
    /// No answer in time; the keyring may still finish saving it.
    Unconfirmed,
}

/// One chat message. Plain text, or text with a screenshot attached.
#[derive(Debug, Clone, Deserialize)]
pub struct Msg {
    pub role: String,
    pub content: String,
    /// PNG bytes sent along with the text as an image part.
    #[serde(skip)]
    pub image: Option<Vec<u8>>,
}

impl Serialize for Msg {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("Msg", 2)?;
        st.serialize_field("role", &self.role)?;
        match &self.image {
            None => st.serialize_field("content", &self.content)?,
            Some(png) => {
                use base64::Engine;
                let url = format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(png)
                );
                st.serialize_field(
                    "content",
                    &json!([
                        {"type": "text", "text": self.content},
                        {"type": "image_url", "image_url": {"url": url}},
                    ]),
                )?
            }
        }
        st.end()
    }
}

/// Tokens allowed for the words of one on-screen step: instructions, outline,
/// history and the reply.
const STEP_TEXT_TOKENS: f64 = 4_000.0;

/// A cautious cost for one look-and-act step. The image counts as bytes/750 tokens.
pub fn estimate_step_cost(image_bytes: usize, fallback_price: f64) -> f64 {
    (image_bytes as f64 / 750.0 + STEP_TEXT_TOKENS) * fallback_price
}

impl Msg {
    pub fn new(role: &str, content: &str) -> Msg {
        Msg {
            role: role.into(),
            content: content.into(),
            image: None,
        }
    }
    /// A user message with a screenshot (PNG) attached.
    pub fn user_with_image(text: &str, png: &[u8]) -> Msg {
        Msg {
            image: Some(png.to_vec()),
            ..Msg::new("user", text)
        }
    }
    pub fn system(content: &str) -> Msg {
        Msg::new("system", content)
    }
    pub fn user(content: &str) -> Msg {
        Msg::new("user", content)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Text(String),
    ToolCalls(Vec<ToolCall>),
}

/// What a refusal code means for the person, in plain words. The code itself
/// stays in the error's debug form, for logs.
fn status_words(code: u16) -> &'static str {
    match code {
        401 | 403 => "The cloud didn't accept your cloud AI key. You can check it in Settings.",
        402 => {
            "Your cloud AI account has run out of credit. Add some with your provider, then try again."
        }
        429 => "The cloud AI is busy, or has had too many requests. Wait a minute, then try again.",
        500..=599 => "The cloud AI service has a problem on its side. Try again in a little while.",
        _ => "The cloud AI turned my request down. Try again, or check your key in Settings.",
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("I couldn't reach the model.")]
    Unreachable,
    #[error("{}", status_words(*.0))]
    Status(u16),
    #[error("You've reached your monthly limit for cloud AI.")]
    CapReached,
    #[error("The model's answer didn't make sense to me.")]
    BadReply,
    #[error(
        "I couldn't get your OpenRouter key because the keyring is locked or not answering. Unlock it, or add your OpenRouter key in Settings again."
    )]
    KeyringLocked,
    #[error("I couldn't read your cloud spending record, so cloud AI is paused until next month.")]
    SpendRecordUnreadable,
    #[error(
        "I need an AI model for that, and none is set up. Install Ollama and a model that can use tools to run one on this device, or add a cloud key in Settings. If you already did, check that Ollama is running."
    )]
    LocalUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Used {
    Local,
    Cloud,
}

#[async_trait]
pub trait ChatClient: Send + Sync {
    async fn chat(&self, messages: &[Msg], tools: &[Value]) -> Result<Reply, ModelError>;
}

// ------------------------------------------------------------ spending

/// Tracks cloud spend for the current calendar month (UTC).
pub struct SpendTracker {
    cap_usd_per_month: Mutex<f64>,
    state: Mutex<(i64, f64)>, // (month number, spent)
    file: Option<PathBuf>,
    /// True when a damaged record couldn't be kept aside, so the file must
    /// not be written over.
    corrupt: bool,
    /// Estimated cost of requests that are in flight.
    reserved: Mutex<f64>,
}

/// What a damaged record is replaced with: this much "spent" holds the cloud
/// off for the rest of the month under any cap, and the next month starts clean.
const FULLY_SPENT: f64 = 1.0e12;

/// Keeps a copy of a damaged record as `<name>.bad`, `.bad.1`, and so on,
/// never over an earlier copy. The record itself stays where it is (a link,
/// else a copy), so a failure later leaves it in place. The kept copy's path,
/// or None if it couldn't be kept.
fn keep_record_aside(file: &std::path::Path) -> Option<PathBuf> {
    let name = file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    for n in 0..100 {
        let bad = if n == 0 {
            format!("{name}.bad")
        } else {
            format!("{name}.bad.{n}")
        };
        let target = file.with_file_name(bad);
        if target.exists() {
            continue;
        }
        let kept =
            std::fs::hard_link(file, &target).is_ok() || std::fs::copy(file, &target).is_ok();
        return kept.then_some(target);
    }
    None
}

/// Months since year 0 for a point in time, using the civil calendar.
fn month_number(t: SystemTime) -> i64 {
    let days = t
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs() as i64
        / 86_400;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    y * 12 + (m - 1)
}

impl SpendTracker {
    pub fn new(cap_usd_per_month: f64) -> Self {
        SpendTracker {
            cap_usd_per_month: Mutex::new(cap_usd_per_month),
            state: Mutex::new((0, 0.0)),
            file: None,
            corrupt: false,
            reserved: Mutex::new(0.0),
        }
    }

    pub fn unlimited() -> Self {
        Self::new(f64::INFINITY)
    }

    /// Keeps the month's total in a file so a restart doesn't reset the cap.
    pub fn with_file(cap_usd_per_month: f64, file: PathBuf) -> Self {
        let damaged = match std::fs::read_to_string(&file) {
            Ok(text) => match serde_json::from_str::<(i64, f64)>(&text) {
                Ok(v) => Ok(v),
                Err(_) => Err(()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((0, 0.0)),
            Err(_) => Err(()),
        };
        let (saved, corrupt) = match damaged {
            Ok(v) => (v, false),
            Err(()) => {
                // Keep the damaged file, then treat this month as spent and
                // save that, so a restart can't loosen the cap either.
                let held = (month_number(SystemTime::now()), FULLY_SPENT);
                let saved_ok = match keep_record_aside(&file) {
                    Some(copy) => {
                        let ok = crate::text::write_atomic(
                            &file,
                            serde_json::to_string(&held).unwrap_or_default().as_bytes(),
                        )
                        .is_ok();
                        // Not saved: the damaged file stays in place, so a restart
                        // is paused again; its copy would only pile up.
                        if !ok {
                            let _ = std::fs::remove_file(copy);
                        }
                        ok
                    }
                    None => false,
                };
                (held, !saved_ok)
            }
        };
        SpendTracker {
            cap_usd_per_month: Mutex::new(cap_usd_per_month),
            state: Mutex::new(saved),
            file: Some(file),
            corrupt,
            reserved: Mutex::new(0.0),
        }
    }

    /// The monthly cap in US dollars right now.
    pub fn cap(&self) -> f64 {
        *self
            .cap_usd_per_month
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Changes the monthly cap. The next `reserve` uses it; requests already
    /// in flight keep their reservation. A value that isn't a finite,
    /// non-negative number is ignored.
    pub fn set_cap(&self, usd: f64) {
        if usd.is_finite() && usd >= 0.0 {
            *self
                .cap_usd_per_month
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = usd;
        }
    }

    /// True while the cloud is paused because the saved spending record
    /// couldn't be read. It lifts when the month rolls over.
    pub fn is_corrupt(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.0 == month_number(SystemTime::now()) && st.1 >= FULLY_SPENT
    }

    /// Holds back an estimated cost for a request that is about to be sent, so
    /// several at once can't go past the cap. `None` if there isn't room.
    pub fn reserve(self: &Arc<Self>, estimate_usd: f64) -> Option<Reservation> {
        let mut reserved = self.reserved.lock().unwrap();
        if self.remaining() - *reserved < estimate_usd {
            return None;
        }
        *reserved += estimate_usd;
        Some(Reservation {
            tracker: self.clone(),
            estimate: estimate_usd,
            settled: false,
        })
    }

    pub fn record(&self, usd: f64) {
        self.record_at(usd, SystemTime::now());
    }

    pub fn remaining(&self) -> f64 {
        self.remaining_at(SystemTime::now())
    }

    pub fn record_at(&self, usd: f64, now: SystemTime) {
        let month = month_number(now);
        let mut st = self.state.lock().unwrap();
        if st.0 != month {
            *st = (month, 0.0);
        }
        st.1 += usd.max(0.0);
        if let Some(f) = self.file.as_ref().filter(|_| !self.corrupt) {
            if let Some(dir) = f.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = crate::text::write_atomic(
                f,
                serde_json::to_string(&*st).unwrap_or_default().as_bytes(),
            );
        }
    }

    pub fn remaining_at(&self, now: SystemTime) -> f64 {
        let st = self.state.lock().unwrap();
        let spent = if st.0 == month_number(now) { st.1 } else { 0.0 };
        (self.cap() - spent).max(0.0)
    }

    /// This month's spend and the cap: `(spent, cap)`.
    pub fn snapshot(&self) -> (f64, f64) {
        let cap = self.cap();
        let st = self.state.lock().unwrap();
        let spent = if st.0 == month_number(SystemTime::now()) {
            st.1.min(cap)
        } else {
            0.0
        };
        (spent, cap)
    }
}

/// A held-back amount. Settle it with the real cost; if it is dropped without
/// settling (the request failed after it may have been billed) the estimate is
/// recorded instead.
pub struct Reservation {
    tracker: Arc<SpendTracker>,
    estimate: f64,
    settled: bool,
}

impl Reservation {
    pub fn settle(mut self, actual_usd: f64) {
        self.settled = true;
        self.release();
        self.tracker.record(actual_usd);
    }

    /// The request never reached the service, so nothing was billed.
    pub fn cancel(mut self) {
        self.settled = true;
        self.release();
    }

    fn release(&self) {
        let mut r = self.tracker.reserved.lock().unwrap();
        *r = (*r - self.estimate).max(0.0);
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.settled {
            self.release();
            self.tracker.record(self.estimate);
        }
    }
}

// -------------------------------------------------------------- client

/// The tokens one call used, as its reply's `usage` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

impl Usage {
    /// The reply's `usage`, if it has its token counts.
    fn of(reply: &Value) -> Option<Usage> {
        let u = &reply["usage"];
        Some(Usage {
            prompt_tokens: u["prompt_tokens"].as_u64()?,
            completion_tokens: u["completion_tokens"].as_u64()?,
        })
    }
}

pub struct OpenAiCompatClient {
    pub base_url: String,
    pub model: String,
    pub key: Option<String>,
    pub spend: Arc<SpendTracker>,
    /// Text sent to a cloud service is scanned and secrets are hidden.
    mask: bool,
    fallback_usd_per_token: f64,
    http: reqwest::Client,
    /// The last answered call's usage (one session uses a client at a
    /// time; read it right after the call).
    last_usage: std::sync::Mutex<Option<Usage>>,
}

impl OpenAiCompatClient {
    fn build(
        base_url: String,
        model: &str,
        key: Option<String>,
        spend: Arc<SpendTracker>,
        mask: bool,
    ) -> Self {
        let builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120));
        // A model on this device is reached only at its own address: no
        // redirect is followed and no proxy is used, so nothing sent to it
        // (the screen's outline, with "This device only" on) goes elsewhere.
        let builder = if mask {
            builder
        } else {
            builder
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
        };
        let http = builder.build().expect("http client");
        OpenAiCompatClient {
            base_url,
            model: model.into(),
            key,
            spend,
            mask,
            fallback_usd_per_token: DEFAULT_FALLBACK_USD_PER_TOKEN,
            http,
            last_usage: std::sync::Mutex::new(None),
        }
    }

    /// A model running on this device. No key, no masking, no cost.
    pub fn local(base_url: String, model: &str) -> Self {
        Self::build(
            base_url,
            model,
            None,
            Arc::new(SpendTracker::unlimited()),
            false,
        )
    }

    /// Price per token to assume when a reply doesn't include its cost.
    pub fn with_fallback_price(mut self, usd_per_token: f64) -> Self {
        self.fallback_usd_per_token = usd_per_token;
        self
    }

    /// What a cloud reply cost: the reported cost, else a cautious estimate.
    fn cost_of(&self, reply: &Value, request_chars: usize) -> f64 {
        let usage = &reply["usage"];
        let reported = usage["cost"].as_f64().unwrap_or(0.0);
        if !self.mask || reported > 0.0 {
            return reported.max(0.0);
        }
        let mut tokens = usage["total_tokens"].as_u64().unwrap_or(0);
        if tokens == 0 {
            tokens = usage["prompt_tokens"].as_u64().unwrap_or(0)
                + usage["completion_tokens"].as_u64().unwrap_or(0);
        }
        if tokens == 0 {
            // No usage at all: roughly four characters per token, both ways.
            let reply_chars = reply.to_string().len();
            tokens = (((request_chars + reply_chars) / 4) as u64).max(1);
        }
        tokens as f64 * self.fallback_usd_per_token
    }

    /// The tokens the last answered call used, if its reply said.
    pub fn last_usage(&self) -> Option<Usage> {
        *self.last_usage.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A cloud model. Secrets are masked before anything is sent.
    pub fn cloud(base_url: String, model: &str, key: String, spend: Arc<SpendTracker>) -> Self {
        Self::build(base_url, model, Some(key), spend, true)
    }
}

#[async_trait]
impl ChatClient for OpenAiCompatClient {
    async fn chat(&self, messages: &[Msg], tools: &[Value]) -> Result<Reply, ModelError> {
        self.chat_observed(messages, tools, &|| {}).await
    }
}

impl OpenAiCompatClient {
    /// Like `chat`, and calls `before_send` once the request is ready and
    /// paid for, right before it goes out. It isn't called when the request
    /// is stopped first (for example by the spending cap).
    pub async fn chat_observed(
        &self,
        messages: &[Msg],
        tools: &[Value],
        before_send: &(dyn Fn() + Send + Sync),
    ) -> Result<Reply, ModelError> {
        // A call that gets no answer used nothing anyone can read.
        *self.last_usage.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let messages: Vec<Msg> = messages
            .iter()
            .map(|m| Msg {
                role: m.role.clone(),
                content: if self.mask {
                    mask_secrets(&m.content)
                } else {
                    m.content.clone()
                },
                image: m.image.clone(),
            })
            .collect();
        let mut body = json!({ "model": self.model, "messages": messages });
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools.to_vec());
        }
        if self.mask {
            // OpenRouter: include the cost of the request in the reply.
            body["usage"] = json!({ "include": true });
            // Only providers that do not keep or train on prompts may serve
            // the request; if none is left, the request fails rather than
            // going to one that does.
            body["provider"] = json!({ "data_collection": "deny" });
        }
        // Screenshots count as bytes/750 tokens, not as their base64 text.
        let image_bytes: usize = messages
            .iter()
            .filter_map(|m| m.image.as_ref())
            .map(Vec::len)
            .sum();
        let base64_chars: usize = messages
            .iter()
            .filter_map(|m| m.image.as_ref())
            .map(|i| i.len().div_ceil(3) * 4)
            .sum();
        let request_chars = (body.to_string().len() - base64_chars) + image_bytes / 750 * 4;
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let mut req = self.http.post(url).json(&body);
        if let Some(k) = &self.key {
            req = req.bearer_auth(k);
        }
        // Cloud requests hold back an estimate first, and pay the estimate if
        // they fail after the service may already have billed for them.
        let reservation = if self.mask {
            let mut estimate = (request_chars / 4).max(1) as f64 * self.fallback_usd_per_token;
            if image_bytes > 0 {
                // A screen step holds back at least the full step estimate.
                estimate =
                    estimate.max(estimate_step_cost(image_bytes, self.fallback_usd_per_token));
            }
            Some(self.spend.reserve(estimate).ok_or(ModelError::CapReached)?)
        } else {
            None
        };
        before_send();
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                if e.is_connect()
                    && let Some(r) = reservation
                {
                    r.cancel(); // never reached the service
                }
                return Err(ModelError::Unreachable);
            }
        };
        let status = resp.status();
        if !status.is_success() {
            // Turned away before any work was done: nothing was billed.
            if matches!(status.as_u16(), 401 | 403 | 429)
                && let Some(r) = reservation
            {
                r.cancel();
            }
            return Err(ModelError::Status(status.as_u16()));
        }
        let v: Value = resp.json().await.map_err(|_| ModelError::BadReply)?;
        *self.last_usage.lock().unwrap_or_else(|e| e.into_inner()) = Usage::of(&v);
        let cost = self.cost_of(&v, request_chars);
        match reservation {
            Some(r) => r.settle(cost),
            None => self.spend.record(cost),
        }
        parse_reply(&v)
    }
}

fn parse_reply(v: &Value) -> Result<Reply, ModelError> {
    let msg = &v["choices"][0]["message"];
    if let Some(calls) = msg["tool_calls"].as_array().filter(|c| !c.is_empty()) {
        let mut out = Vec::new();
        for c in calls {
            let name = c["function"]["name"].as_str().ok_or(ModelError::BadReply)?;
            let args = match &c["function"]["arguments"] {
                Value::String(s) if s.trim().is_empty() => json!({}),
                Value::String(s) => serde_json::from_str(s).map_err(|_| ModelError::BadReply)?,
                Value::Null => json!({}),
                other => other.clone(),
            };
            out.push(ToolCall {
                tool: crate::tool::from_wire_name(name),
                args,
            });
        }
        return Ok(Reply::ToolCalls(out));
    }
    match msg["content"].as_str() {
        Some(t) => Ok(Reply::Text(t.to_string())),
        None => Err(ModelError::BadReply),
    }
}

// ------------------------------------------------------------- chooser

pub struct ModelChooser {
    local: Arc<dyn ChatClient>,
    cloud_base_url: String,
    cloud_model: Mutex<String>,
    secrets: Arc<dyn SecretStore>,
    spend: Arc<SpendTracker>,
    device_only: Arc<AtomicBool>,
    fallback_usd_per_token: f64,
    secret_timeout: Duration,
    key_save_timeout: Duration,
    /// Answers cloud requests in place of the real cloud (pretend systems only).
    cloud_client: Option<Arc<dyn ChatClient>>,
    local_url: String,
    models_file: Option<PathBuf>,
    /// agentd's config file; its `[models]` table names a model per job.
    config_file: Option<PathBuf>,
    config_lock: Mutex<()>,
}

/// Why a job's model couldn't be set. Always plain words.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum JobModelError {
    #[error(
        "That isn't a model name I can use. Use letters, numbers and . _ : / - only, up to 80 characters."
    )]
    BadName,
    #[error("Chat always uses the default model, so there's nothing to choose for it.")]
    ChatJob,
    #[error("I don't have a place to save that on this computer.")]
    NoConfig,
    #[error("I couldn't save that. Your settings file may be damaged, so I left it alone.")]
    Save,
}

/// The `[models]` key for a job; chat has none (it uses the default model).
fn job_key(job: Job) -> Option<&'static str> {
    match job {
        Job::Chat => None,
        Job::Document => Some("document"),
        Job::Sheet => Some("sheet"),
        Job::Slides => Some("slides"),
        Job::App => Some("app"),
        Job::Rewrite => Some("rewrite"),
    }
}

/// `^[A-Za-z0-9._:/-]{1,80}$`
pub fn valid_model_name(name: &str) -> bool {
    !is_router_alias(name)
        && (1..=80).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
}

/// A model chosen for one kind of work. It talks to the cloud with that job's
/// model (the default cloud model when none is set), or to this device while
/// "This device only" is on.
pub struct JobClient {
    job: Job,
    model: String,
    device_only: bool,
    local: Arc<dyn ChatClient>,
    cloud_base_url: String,
    secrets: Arc<dyn SecretStore>,
    spend: Arc<SpendTracker>,
    fallback_usd_per_token: f64,
    secret_timeout: Duration,
    cloud_client: Option<Arc<dyn ChatClient>>,
}

impl JobClient {
    pub fn job(&self) -> Job {
        self.job
    }

    /// The cloud model this job uses.
    pub fn model(&self) -> &str {
        &self.model
    }
}

#[async_trait]
impl ChatClient for JobClient {
    async fn chat(&self, messages: &[Msg], tools: &[Value]) -> Result<Reply, ModelError> {
        if self.device_only {
            return self
                .local
                .chat(messages, tools)
                .await
                .map_err(|_| ModelError::LocalUnavailable);
        }
        if let Some(client) = &self.cloud_client {
            return client.chat(messages, tools).await;
        }
        let secrets = self.secrets.clone();
        let lookup = tokio::task::spawn_blocking(move || secrets.get(OPENROUTER_KEY));
        let key = match tokio::time::timeout(self.secret_timeout, lookup).await {
            Ok(joined) => joined.ok().flatten().filter(|k| !k.trim().is_empty()),
            Err(_) => None,
        };
        let Some(key) = key else {
            return Err(ModelError::Unreachable);
        };
        if self.spend.is_corrupt() {
            return Err(ModelError::SpendRecordUnreadable);
        }
        if self.spend.remaining() <= 0.0 {
            return Err(ModelError::CapReached);
        }
        OpenAiCompatClient::cloud(
            self.cloud_base_url.clone(),
            &self.model,
            key,
            self.spend.clone(),
        )
        .with_fallback_price(self.fallback_usd_per_token)
        .chat(messages, tools)
        .await
    }
}

/// What to tell the person when the cloud couldn't answer and this device did.
fn cloud_fallback_notice(e: &ModelError) -> &'static str {
    match e {
        ModelError::Status(401 | 403) => {
            "The cloud didn't accept your OpenRouter key, so I used this device instead. You can check the key in Settings."
        }
        ModelError::CapReached => {
            "You've reached your monthly limit for cloud AI, so I used this device instead."
        }
        ModelError::Status(402) => {
            "Your cloud AI account has run out of credit, so I used this device instead."
        }
        ModelError::Status(429) => "The cloud AI is busy right now, so I used this device instead.",
        ModelError::Status(500..=599) => {
            "The cloud AI service has a problem, so I used this device instead."
        }
        ModelError::KeyringLocked => {
            "I couldn't get your OpenRouter key because the keyring is locked or not answering. Unlock it, or add your OpenRouter key in Settings again. I used this device instead."
        }
        ModelError::SpendRecordUnreadable => {
            "I couldn't read your cloud spending record, so cloud AI is paused until next month. I used this device instead."
        }
        _ => "I couldn't reach the cloud, so I used this device instead.",
    }
}

/// Why a screen-reading model couldn't be set up. Always plain words.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct VisionSetupError(pub String);

/// A screen-reading model with its spending check.
pub struct VisionRoute {
    pub model: Arc<dyn VisionModel>,
    pub budget: Arc<dyn Budget>,
    pub used: Used,
}

/// True when `url` is plain HTTP(S) to this computer's loopback address:
/// with "This device only" on, nothing may leave it.
fn is_this_device(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    if !matches!(u.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = u.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// See [`ModelChooser::vision_handle`].
#[derive(Clone)]
pub struct VisionHandle {
    secrets: Arc<dyn SecretStore>,
    spend: Arc<SpendTracker>,
    device_only: Arc<AtomicBool>,
    cloud_base_url: String,
    local_url: String,
    models_file: Option<PathBuf>,
    fallback_usd_per_token: f64,
    secret_timeout: Duration,
}

impl VisionHandle {
    pub fn is_device_only(&self) -> bool {
        self.device_only.load(Ordering::SeqCst)
    }

    fn configured_model(&self, key: &str) -> Option<String> {
        let m = crate::models_cmd::read_models(self.models_file.as_ref()?).ok()?;
        match key {
            "local_vision_model" => m.local_vision_model,
            "local_agent_model" => m.local_agent_model,
            _ => m.cloud_vision_model,
        }
    }

    /// The on-device text model for the text loop (`local_agent_model`,
    /// Task 38), with no spending check. It reads the screen's outline
    /// only: its prompt and tools are the short on-device ones, and it
    /// never sends a picture. Its server must be on this device.
    pub async fn route_local_text(&self) -> Result<VisionRoute, VisionSetupError> {
        let Some(model) = self.configured_model("local_agent_model") else {
            return Err(VisionSetupError(
                "I don't know which on-device model to use yet. Choose one with: pikko models set local_agent_model <id>"
                    .into(),
            ));
        };
        if !is_this_device(&self.local_url) {
            return Err(VisionSetupError(
                "The on-device model's address isn't on this computer, so I won't use it.".into(),
            ));
        }
        let client = OpenAiCompatClient::local(self.local_url.clone(), &model);
        Ok(VisionRoute {
            model: Arc::new(OpenAiVisionModel::on_device(Arc::new(client))),
            budget: Arc::new(NoBudget),
            used: Used::Local,
        })
    }

    /// The cloud model with its spending check (`local` false), whatever the switch says.
    pub async fn route(&self, local: bool) -> Result<VisionRoute, VisionSetupError> {
        let key_name = if local {
            "local_vision_model"
        } else {
            "cloud_vision_model"
        };
        let Some(model) = self.configured_model(key_name) else {
            return Err(VisionSetupError(format!(
                "I don't know which {} model to use for reading the screen yet. Choose one with: pikko models set {key_name} <id>",
                if local { "on-device" } else { "cloud" },
            )));
        };
        if local {
            let client = OpenAiCompatClient::local(self.local_url.clone(), &model);
            return Ok(VisionRoute {
                model: Arc::new(OpenAiVisionModel::new(Arc::new(client))),
                budget: Arc::new(NoBudget),
                used: Used::Local,
            });
        }
        let secrets = self.secrets.clone();
        let lookup = tokio::task::spawn_blocking(move || secrets.get(OPENROUTER_KEY));
        let key = match tokio::time::timeout(self.secret_timeout, lookup).await {
            Ok(joined) => joined.ok().flatten().filter(|k| !k.trim().is_empty()),
            Err(_) => None,
        };
        let Some(key) = key else {
            return Err(VisionSetupError(
                "To read the screen with the cloud, add your OpenRouter key in Settings (or unlock the keyring). Or switch on \"This device only\"."
                    .into(),
            ));
        };
        if self.spend.is_corrupt() {
            return Err(VisionSetupError(
                ModelError::SpendRecordUnreadable.to_string(),
            ));
        }
        let client =
            OpenAiCompatClient::cloud(self.cloud_base_url.clone(), &model, key, self.spend.clone())
                .with_fallback_price(self.fallback_usd_per_token);
        Ok(VisionRoute {
            model: Arc::new(OpenAiVisionModel::new(Arc::new(client))),
            budget: Arc::new(SpendBudget::new(
                self.spend.clone(),
                self.fallback_usd_per_token,
            )),
            used: Used::Cloud,
        })
    }
}

impl ModelChooser {
    pub fn new(
        local: Arc<dyn ChatClient>,
        cloud_base_url: String,
        cloud_model: String,
        secrets: Arc<dyn SecretStore>,
        spend: Arc<SpendTracker>,
    ) -> Self {
        ModelChooser {
            local,
            cloud_base_url,
            cloud_model: Mutex::new(cloud_model),
            secrets,
            spend,
            device_only: Arc::new(AtomicBool::new(false)),
            fallback_usd_per_token: DEFAULT_FALLBACK_USD_PER_TOKEN,
            secret_timeout: Duration::from_secs(5),
            key_save_timeout: CLOUD_KEY_SAVE_TIMEOUT,
            cloud_client: None,
            local_url: DEFAULT_LOCAL_URL.into(),
            models_file: None,
            config_file: None,
            config_lock: Mutex::new(()),
        }
    }

    /// agentd's config file (its `[models]` table names a model per job).
    pub fn with_config_file(mut self, file: PathBuf) -> Self {
        self.config_file = Some(file);
        self
    }

    /// The model named for `job` in `[models]`, if one is set and valid.
    fn job_model(&self, job: Job) -> Option<String> {
        let key = job_key(job)?;
        let text = std::fs::read_to_string(self.config_file.as_ref()?).ok()?;
        let table: toml::Table = text.parse().ok()?;
        let name = table.get("models")?.as_table()?.get(key)?.as_str()?.trim();
        valid_model_name(name).then(|| name.to_string())
    }

    /// The client for one kind of work: the model named in `[models]`, else
    /// the default cloud model.
    pub fn for_job(&self, job: Job) -> JobClient {
        JobClient {
            job,
            model: self.job_model(job).unwrap_or_else(|| self.cloud_model()),
            device_only: self.is_device_only(),
            local: self.local.clone(),
            cloud_base_url: self.cloud_base_url.clone(),
            secrets: self.secrets.clone(),
            spend: self.spend.clone(),
            fallback_usd_per_token: self.fallback_usd_per_token,
            secret_timeout: self.secret_timeout,
            cloud_client: self.cloud_client.clone(),
        }
    }

    /// Names the model for one kind of work, saving `[models]` atomically.
    /// Other settings in the file are kept.
    pub fn set_job_model(&self, job: Job, model: &str) -> Result<(), JobModelError> {
        let key = job_key(job).ok_or(JobModelError::ChatJob)?;
        if !valid_model_name(model) {
            return Err(JobModelError::BadName);
        }
        let path = self.config_file.as_ref().ok_or(JobModelError::NoConfig)?;
        let _guard = self.config_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut table: toml::Table = match std::fs::read_to_string(path) {
            Ok(text) => text.parse().map_err(|_| JobModelError::Save)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
            Err(_) => return Err(JobModelError::Save),
        };
        let models = table
            .entry("models")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .ok_or(JobModelError::Save)?;
        models.insert(key.into(), toml::Value::String(model.into()));
        let text = toml::to_string(&table).map_err(|_| JobModelError::Save)?;
        crate::text::write_atomic(path, text.as_bytes()).map_err(|_| JobModelError::Save)
    }

    /// True when work for the cloud would really go there now: a key is
    /// stored, "This device only" is off, and the spend cap isn't reached.
    /// (Async because looking for the key may wait on the keyring.)
    pub async fn will_use_cloud(&self) -> bool {
        if self.is_device_only() {
            return false;
        }
        if self.cloud_client.is_some() {
            return true;
        }
        matches!(self.lookup_key().await, Ok(Some(_)))
            && !self.spend.is_corrupt()
            && self.spend.remaining() > 0.0
    }

    /// The spending tracker, so the monthly cap can be changed.
    pub fn spend(&self) -> &Arc<SpendTracker> {
        &self.spend
    }

    /// Sends cloud requests to this client instead of the real cloud: no key,
    /// no spending, no network. For pretend systems and tests only. The
    /// "This device only" switch still applies.
    pub fn with_cloud_client(mut self, client: Arc<dyn ChatClient>) -> Self {
        self.cloud_client = Some(client);
        self
    }

    /// Where the on-device assistant listens (for screen-reading).
    pub fn with_local_url(mut self, url: String) -> Self {
        self.local_url = url;
        self
    }

    /// The file that names the screen-reading models (default `~/.config/pikko/models.toml`).
    pub fn with_models_file(mut self, file: PathBuf) -> Self {
        self.models_file = Some(file);
        self
    }

    fn models_path(&self) -> Option<PathBuf> {
        self.models_file
            .clone()
            .or_else(crate::models_cmd::default_models_file)
    }

    /// Picks the screen-reading model: the one on this device in "This device
    /// only" mode, else the cloud one. Model names come from `models.toml`.
    pub async fn vision_routed(&self, device_only: bool) -> Result<VisionRoute, VisionSetupError> {
        self.vision_for(device_only || self.is_device_only()).await
    }

    /// The cloud screen-reading model, whatever the switch says. The caller
    /// has already refused when "This device only" is on.
    pub async fn cloud_vision_routed(&self) -> Result<VisionRoute, VisionSetupError> {
        self.vision_for(false).await
    }

    async fn vision_for(&self, local: bool) -> Result<VisionRoute, VisionSetupError> {
        self.vision_handle().route(local).await
    }

    /// Everything needed to pick the screen-reading model, shareable with the
    /// part of agentd that looks at the screen. It follows the "This device
    /// only" switch; the other settings are those at the time it is made.
    pub fn vision_handle(&self) -> VisionHandle {
        VisionHandle {
            secrets: self.secrets.clone(),
            spend: self.spend.clone(),
            device_only: self.device_only.clone(),
            cloud_base_url: self.cloud_base_url.clone(),
            local_url: self.local_url.clone(),
            models_file: self.models_path(),
            fallback_usd_per_token: self.fallback_usd_per_token,
            secret_timeout: self.secret_timeout,
        }
    }

    /// How long to wait for the keyring before giving up.
    pub fn with_secret_timeout(mut self, timeout: Duration) -> Self {
        self.secret_timeout = timeout;
        self
    }

    pub fn with_fallback_price(mut self, usd_per_token: f64) -> Self {
        self.fallback_usd_per_token = usd_per_token;
        self
    }

    /// The cloud model new requests use.
    pub fn cloud_model(&self) -> String {
        let m = self
            .cloud_model
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if is_router_alias(&m) {
            DEFAULT_CLOUD_MODEL.to_string()
        } else {
            m
        }
    }

    /// Changes the cloud model for the next request.
    pub fn set_cloud_model(&self, model: &str) {
        *self.cloud_model.lock().unwrap_or_else(|e| e.into_inner()) = model.to_string();
    }

    /// Changes the monthly cloud limit for the next request.
    pub fn set_spend_cap(&self, usd: f64) {
        self.spend.set_cap(usd);
    }

    /// This month's cloud spend and the limit: `(spent, cap)`.
    pub fn spend_snapshot(&self) -> (f64, f64) {
        self.spend.snapshot()
    }

    /// The "This device only" switch.
    pub fn set_device_only(&self, on: bool) {
        self.device_only.store(on, Ordering::SeqCst);
    }

    pub fn is_device_only(&self) -> bool {
        self.device_only.load(Ordering::SeqCst)
    }

    /// The cloud key, looked up off the async thread and given at most the
    /// secret timeout. `Err` means the keyring didn't answer in time; a blank
    /// key counts as no key.
    async fn lookup_key(&self) -> Result<Option<String>, ()> {
        let secrets = self.secrets.clone();
        let lookup = tokio::task::spawn_blocking(move || secrets.get(OPENROUTER_KEY));
        match tokio::time::timeout(self.secret_timeout, lookup).await {
            Ok(joined) => Ok(joined.ok().flatten().filter(|k| !k.trim().is_empty())),
            Err(_) => Err(()),
        }
    }

    /// Stores the cloud key (trimmed) in the secret store, off the async
    /// thread. Returns only whether it was saved: the store's error is
    /// dropped unread, as it could quote what it was given. The key is
    /// dropped (and wiped) as soon as the store has it.
    pub async fn store_cloud_key(&self, key: SecretString) -> KeySave {
        let secrets = self.secrets.clone();
        let store = tokio::task::spawn_blocking(move || {
            secrets.set(OPENROUTER_KEY, key.expose().trim()).is_ok()
        });
        match tokio::time::timeout(self.key_save_timeout, store).await {
            Ok(Ok(true)) => KeySave::Saved,
            Ok(_) => KeySave::Failed,
            Err(_) => KeySave::Unconfirmed,
        }
    }

    /// How long saving the cloud key may take before the reply says it
    /// couldn't be confirmed.
    pub fn with_key_save_timeout(mut self, timeout: Duration) -> Self {
        self.key_save_timeout = timeout;
        self
    }

    /// True when a cloud key is stored. The key itself never leaves here.
    pub async fn cloud_configured(&self) -> bool {
        matches!(self.lookup_key().await, Ok(Some(_)))
    }

    async fn ask_local(&self, msgs: &[Msg], tools: &[Value]) -> Result<Reply, ModelError> {
        self.local
            .chat(msgs, tools)
            .await
            .map_err(|_| ModelError::LocalUnavailable)
    }

    /// Runs the request where the route says, falling back to this device with
    /// a plain notice when the cloud can't be used.
    pub async fn chat_routed(
        &self,
        route: Route,
        msgs: &[Msg],
        tools: &[Value],
    ) -> Result<(Reply, Used, Option<String>), ModelError> {
        self.chat_routed_observed(route, msgs, tools, &|_| {}).await
    }

    /// Like [`chat_routed`](Self::chat_routed), and calls `on_route` right
    /// before each real model request with where it goes: `Cloud` before the
    /// cloud request, `Local` before the request on this device (again after a
    /// cloud attempt that fell back). Nothing is reported for a request that
    /// is never made, so the report is never a guess.
    pub async fn chat_routed_observed(
        &self,
        route: Route,
        msgs: &[Msg],
        tools: &[Value],
        on_route: &(dyn Fn(Used) + Send + Sync),
    ) -> Result<(Reply, Used, Option<String>), ModelError> {
        let local = |notice: Option<String>| async move {
            on_route(Used::Local);
            self.ask_local(msgs, tools)
                .await
                .map(|r| (r, Used::Local, notice))
        };
        // The cloud failed with `e`: this device answers, or, when it can't
        // either, the person hears about the cloud's problem (a busy service,
        // no credit), not that no model is set up.
        let after_cloud = |e: ModelError| async move {
            let notice = cloud_fallback_notice(&e).to_string();
            match local(Some(notice)).await {
                Err(ModelError::LocalUnavailable) => Err(e),
                other => other,
            }
        };
        if route != Route::Cloud || self.device_only.load(Ordering::SeqCst) {
            return local(None).await;
        }

        if let Some(client) = &self.cloud_client {
            on_route(Used::Cloud);
            return match client.chat(msgs, tools).await {
                Ok(r) => Ok((r, Used::Cloud, None)),
                Err(e) => after_cloud(e).await,
            };
        }

        let key = match self.lookup_key().await {
            Ok(key) => key,
            Err(()) => return after_cloud(ModelError::KeyringLocked).await,
        };
        let Some(key) = key else {
            return local(Some(
                "To use the cloud, add your OpenRouter key in Settings. I used this device instead.".into(),
            ))
            .await;
        };
        if self.spend.is_corrupt() {
            return after_cloud(ModelError::SpendRecordUnreadable).await;
        }
        if self.spend.remaining() <= 0.0 {
            return after_cloud(ModelError::CapReached).await;
        }
        let client = OpenAiCompatClient::cloud(
            self.cloud_base_url.clone(),
            &self.cloud_model(),
            key,
            self.spend.clone(),
        )
        .with_fallback_price(self.fallback_usd_per_token);
        // Reported only once the request is really about to go out.
        match client
            .chat_observed(msgs, tools, &|| on_route(Used::Cloud))
            .await
        {
            Ok(r) => Ok((r, Used::Cloud, None)),
            Err(e) => after_cloud(e).await,
        }
    }
}
