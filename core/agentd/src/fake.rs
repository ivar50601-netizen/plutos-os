//! A pretend system for tests: canned answers instead of real programs, and a
//! small home folder with a few things to clean up.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
#[cfg(feature = "test-hooks")]
use pikko_agent::computer::pap::{Turn, turns_text};
use pikko_agent::model::{ChatClient, ModelError, Msg, Reply};
use pikko_agent::tool::ToolError;
use pikko_agent::tools::media::{MediaCmd, MediaControl};
use pikko_agent::undo::{CommandRunner, UndoError};
use serde_json::Value;

pub struct FakeSystem;

impl CommandRunner for FakeSystem {
    fn run(&self, argv: &[&str]) -> Result<String, UndoError> {
        Ok(match argv {
            ["brightnessctl", "-m"] => "fake,backlight,500,50%,1000".to_string(),
            ["wpctl", "get-volume", ..] => "Volume: 0.50".to_string(),
            [
                "gsettings",
                "get",
                "org.gnome.desktop.interface",
                "text-scaling-factor",
            ] => "1.0".to_string(),
            _ => String::new(),
        })
    }
}

pub fn seed_home(home: &Path) -> std::io::Result<()> {
    let installer = home.join("Downloads/setup.deb");
    fs::create_dir_all(installer.parent().unwrap())?;
    fs::write(&installer, vec![1u8; 4096])?;
    fs::OpenOptions::new()
        .write(true)
        .open(&installer)?
        .set_modified(SystemTime::now() - Duration::from_secs(45 * 86_400))?;
    // Two pdfs for the file search.
    fs::create_dir_all(home.join("Documents/School"))?;
    fs::write(home.join("Documents/report.pdf"), vec![4u8; 1500])?;
    fs::write(home.join("Documents/School/invoice.pdf"), vec![5u8; 700])?;
    fs::create_dir_all(home.join(".cache/thumbnails"))?;
    fs::write(home.join(".cache/thumbnails/a.png"), vec![2u8; 8192])?;
    fs::create_dir_all(home.join(".local/share/Trash/files"))?;
    fs::write(
        home.join(".local/share/Trash/files/old.iso"),
        vec![3u8; 2048],
    )?;
    Ok(())
}

/// The canned answer to a `SuggestCommand` for `# find big files`, or `None`
/// for any other request.
fn canned_suggestion(messages: &[Msg]) -> Option<Reply> {
    let is_suggest = messages.first().is_some_and(|m| {
        m.content
            .starts_with("Suggest one single-line shell command")
    });
    let asked = messages
        .last()?
        .content
        .trim()
        .trim_start_matches('#')
        .trim()
        .to_lowercase();
    (is_suggest && asked == "find big files").then(|| {
        Reply::Text(
            r#"{"command":"du -ah ~/Downloads | sort -rh | head -n 10","parts":[{"bit":"du -ah ~/Downloads","means":"measure the size of everything in Downloads"},{"bit":"sort -rh","means":"put the biggest first"},{"bit":"head -n 10","means":"keep only the first ten lines"}]}"#
                .into(),
        )
    })
}

/// A pretend cloud that answers every request the same way, in this process.
/// Nothing goes over the network.
pub struct FakeCloud;

#[async_trait]
impl ChatClient for FakeCloud {
    async fn chat(&self, messages: &[Msg], tools: &[Value]) -> Result<Reply, ModelError> {
        if let Some(calls) = scripted_ask_calls(messages, tools) {
            return Ok(calls);
        }
        Ok(canned_suggestion(messages)
            .unwrap_or_else(|| Reply::Text("(pretend cloud reply)".into())))
    }
}

/// Debug builds only: a request that starts with `#script` is answered (by the
/// pretend model on this device and the pretend cloud alike) with
/// the tool calls in the JSON file `PIKKO_TEST_ASK_SCRIPT` names (as for
/// [`scripted_job_calls`]), but only those of the tools the request was
/// offered; with none left it answers in words. So a test sees what a model
/// could and couldn't make run.
fn scripted_ask_calls(messages: &[Msg], tools: &[Value]) -> Option<Reply> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let path = std::env::var_os("PIKKO_TEST_ASK_SCRIPT")?;
    let last = messages.last()?;
    if last.role != "user" || !last.content.trim_start().starts_with("#script") {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let calls: Vec<pikko_agent::tool::ToolCall> = serde_json::from_str(&text).ok()?;
    let offered = |tool: &str| {
        let wire = pikko_agent::tool::wire_name(tool);
        tools
            .iter()
            .any(|t| t["function"]["name"].as_str() == Some(wire.as_str()))
    };
    let calls: Vec<_> = calls.into_iter().filter(|c| offered(&c.tool)).collect();
    if calls.is_empty() {
        return Some(Reply::Text(
            "(pretend model: that tool wasn't offered)".into(),
        ));
    }
    Some(Reply::ToolCalls(calls))
}

/// A pretend model on this device: it only knows the canned suggestion, and
/// is "not running" for everything else, as before.
pub struct FakeLocal;

#[async_trait]
impl ChatClient for FakeLocal {
    async fn chat(&self, messages: &[Msg], tools: &[Value]) -> Result<Reply, ModelError> {
        if let Some(calls) = scripted_job_calls(messages) {
            return Ok(calls);
        }
        if let Some(calls) = scripted_ask_calls(messages, tools) {
            return Ok(calls);
        }
        canned_suggestion(messages).ok_or(ModelError::Unreachable)
    }
}

/// Debug builds only: a standing job's run is answered with the tool calls in
/// the JSON file `PIKKO_TEST_JOB_SCRIPT` names (an array of
/// `{"tool": ..., "args": {...}}`), so a test can drive a real run.
fn scripted_job_calls(messages: &[Msg]) -> Option<Reply> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let path = std::env::var_os("PIKKO_TEST_JOB_SCRIPT")?;
    // A job with a grant works in a loop: once the steps' results are sent
    // back, the pretend model answers in words.
    if messages
        .last()
        .is_some_and(|m| m.content.starts_with("Results of the steps you asked for"))
        && messages
            .iter()
            .any(|m| m.content.starts_with("You are running a standing job"))
    {
        return Some(Reply::Text("Tidied.".into()));
    }
    let is_job = messages
        .last()
        .is_some_and(|m| m.content.starts_with("You are running a standing job"));
    if !is_job {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    let calls: Vec<pikko_agent::tool::ToolCall> = serde_json::from_str(&text).ok()?;
    Some(Reply::ToolCalls(calls))
}

/// A pretend music player that always answers. Nothing is played.
pub struct FakeMedia;

#[async_trait]
impl MediaControl for FakeMedia {
    async fn send(&self, cmd: MediaCmd) -> Result<String, ToolError> {
        Ok(cmd.done_message().into())
    }
}

/// A pretend on-device model that gives the same answer to every request
/// (window grouping tests). Nothing is run.
pub struct ScriptedLocal(pub String);

#[async_trait]
impl ChatClient for ScriptedLocal {
    async fn chat(&self, _messages: &[Msg], _tools: &[Value]) -> Result<Reply, ModelError> {
        Ok(Reply::Text(self.0.clone()))
    }
}

/// A pretend screen-reading model (test builds only). It writes the picture it
/// was given to `dump/last.png`: the only way a screenshot reaches disk.
#[cfg(feature = "test-hooks")]
pub struct FakeVision {
    pub dump: Option<std::path::PathBuf>,
    pub text: String,
    pub delay: Duration,
}

#[cfg(feature = "test-hooks")]
impl FakeVision {
    /// Writes the element list the model was shown to `dump/outline.txt`, if a dump folder was asked for.
    fn dump_outline(&self, outline: &str) {
        if let Some(dir) = &self.dump {
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(dir.join("outline.txt"), outline);
        }
    }

    /// Writes what the model was told of the session's earlier steps to
    /// `dump/history.txt`, one step a line, if a dump folder was asked for.
    fn dump_history(&self, history: &[String]) {
        if let Some(dir) = &self.dump {
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(dir.join("history.txt"), history.join("\n"));
        }
    }

    /// Writes the picture to `dump/last.png`, if a dump folder was asked for.
    fn dump_picture(&self, screenshot_png: &[u8]) {
        if let Some(dir) = &self.dump {
            let _ = fs::create_dir_all(dir);
            // Written whole, then moved into place, so a reader never sees half a picture.
            let tmp = dir.join(".last.png.tmp");
            if fs::write(&tmp, screenshot_png).is_ok() {
                let _ = fs::rename(&tmp, dir.join("last.png"));
            }
        }
    }
}

#[cfg(feature = "test-hooks")]
#[async_trait]
impl pikko_agent::computer::VisionModel for FakeVision {
    async fn next_action(
        &self,
        _goal: &str,
        _screenshot_png: &[u8],
        _outline: &str,
        _history: &[String],
    ) -> Result<(String, Value), ModelError> {
        Err(ModelError::BadReply)
    }

    async fn describe(&self, screenshot_png: &[u8], _outline: &str) -> Result<String, ModelError> {
        self.dump_picture(screenshot_png);
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        Ok(self.text.clone())
    }
}

/// The pretend model for `do`: the actions of a script file, one per model
/// call, from a JSON array of `{ "tool": ..., "args": {...}, "repeat": N }`.
/// A step's args may name an element on screen instead of giving its id:
/// `"element_name": "Apply"` (and `"role": "AXButton"` to choose between
/// same-named things) is turned into `"element": <id>` from the outline the
/// session showed the model. `repeat` plays a step N times; with
/// `"until": "Item 150"` it stops early, once something by that name is in
/// what the model was shown (a scroll until a row shows; in the text loop,
/// its newest line must not say `offscreen`). Looks are answered
/// by the plain pretend model; the picture each step was shown is dumped like
/// a look's (`--fake-vision-dump`), with the step history it was given
/// (`history.txt`).
///
/// The text-first loop (`[pap] text_loop`) plays the same script, one step
/// per call (F27). There `element_name` (and `node_name`, for
/// `computer__node__act`) becomes the node's ref (`[#45]`, `[save]`) from
/// the outline and diffs the model was shown, and `role` is the outline's
/// role words (`"switch"`), or a list of them. The turns' text goes to
/// `dump/outline.txt`. It reports no token use (`last_usage` is `None`).
///
/// As the on-device model (`--fake-local-script`, [`ScriptedVision::on_device`])
/// it plays only the tools that model is offered.
#[cfg(feature = "test-hooks")]
pub struct ScriptedVision {
    steps: std::sync::Mutex<std::collections::VecDeque<ScriptStep>>,
    pub looks: FakeVision,
    /// Each model call for an action takes this long to answer (a slow model).
    step_delay: Duration,
    /// As the on-device model (`--fake-local-script`): only these tools
    /// (the ones it is offered) can be played.
    only: Option<Vec<String>>,
}

/// One step of a script: played `left` more times, or until `until` shows.
#[cfg(feature = "test-hooks")]
struct ScriptStep {
    tool: String,
    args: Value,
    until: Option<String>,
    left: u64,
}

#[cfg(feature = "test-hooks")]
impl ScriptedVision {
    /// Reads the script. Errors are words for the person running the test.
    pub fn load(file: &Path, looks: FakeVision) -> Result<Self, String> {
        let text = fs::read_to_string(file).map_err(|e| format!("--fake-vision-script: {e}"))?;
        let steps: Vec<Value> =
            serde_json::from_str(&text).map_err(|e| format!("--fake-vision-script: {e}"))?;
        let mut queue = std::collections::VecDeque::new();
        for step in steps {
            let tool = step
                .get("tool")
                .and_then(Value::as_str)
                .ok_or_else(|| "--fake-vision-script: every step needs a \"tool\"".to_string())?;
            let args = step
                .get("args")
                .cloned()
                .filter(|a| !a.is_null())
                .unwrap_or_else(|| serde_json::json!({}));
            let repeat = step.get("repeat").and_then(Value::as_u64).unwrap_or(1);
            let until = step
                .get("until")
                .and_then(Value::as_str)
                .map(str::to_string);
            if repeat > 0 {
                queue.push_back(ScriptStep {
                    tool: tool.to_string(),
                    args,
                    until,
                    left: repeat,
                });
            }
        }
        Ok(Self {
            steps: std::sync::Mutex::new(queue),
            looks,
            step_delay: Duration::ZERO,
            only: None,
        })
    }

    /// Plays the script as the on-device model (`--fake-local-script`,
    /// Task 39): a step whose tool that model is never offered (a look, a
    /// click by point) gives up in words instead, as a real one can't call it.
    pub fn on_device(mut self) -> Self {
        self.only = Some(
            pikko_agent::computer::device_tool_schemas()
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                .collect(),
        );
        self
    }

    /// The give-up for a tool the model isn't offered, if `tool` is one.
    fn not_offered(&self, tool: &str) -> Option<(String, Value)> {
        let only = self.only.as_ref()?;
        (!only.iter().any(|t| t == tool)).then(|| {
            (
                "computer__session__give_up".into(),
                serde_json::json!({
                    "reason": format!("script: {tool} is not one of the on-device model's tools")
                }),
            )
        })
    }

    /// Makes every model call for an action take `delay` before it answers.
    pub fn with_step_delay(mut self, delay: Duration) -> Self {
        self.step_delay = delay;
        self
    }

    /// The script's next step, after the step delay; the end of the
    /// script is a model that can't answer. `shows(name)` says whether the
    /// model was shown something by that name (for `until`).
    async fn next_step(&self, shows: impl Fn(&str) -> bool) -> Result<(String, Value), ModelError> {
        if !self.step_delay.is_zero() {
            tokio::time::sleep(self.step_delay).await;
        }
        let mut steps = self.steps.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let front = steps.front_mut().ok_or(ModelError::BadReply)?;
            if front.until.as_deref().is_some_and(&shows) {
                steps.pop_front();
                continue;
            }
            front.left -= 1;
            let out = (front.tool.clone(), front.args.clone());
            if front.left == 0 {
                steps.pop_front();
            }
            return Ok(out);
        }
    }
}

/// The id of the first outline entry called `name` (with role `role`, when given).
/// An entry reads `<id> <role> "<name>" at x,y size WxH in "<window>"`.
#[cfg(feature = "test-hooks")]
fn outline_id(outline: &str, name: &str, role: Option<&str>) -> Option<String> {
    outline.lines().find_map(|line| {
        let (id, rest) = line.split_once(' ')?;
        let (entry_role, rest) = rest.split_once(" \"")?;
        let (entry_name, _) = rest.split_once("\" at ")?;
        (entry_name == name && role.is_none_or(|r| r == entry_role)).then(|| id.to_string())
    })
}

/// The roles a script step accepts: `role` as one string or a list.
#[cfg(feature = "test-hooks")]
fn script_roles(args: &Value) -> Option<Vec<String>> {
    match args.get("role")? {
        Value::String(r) => Some(vec![r.clone()]),
        Value::Array(rs) => Some(
            rs.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        ),
        _ => None,
    }
}

/// One outline or diff line of the text loop.
#[cfg(feature = "test-hooks")]
struct OutlineNode<'a> {
    removed: bool,
    reference: &'a str,
    role: &'a str,
    name: String,
    /// Its state words say `offscreen` (a row scrolled away).
    offscreen: bool,
}

/// An outline or diff line, or `None` for an elision line or anything
/// else. A line reads `[<change> ]<ref> <role words>[ "<name>"][ …]`; a
/// removed node's line has no state words.
#[cfg(feature = "test-hooks")]
fn outline_node(line: &str) -> Option<OutlineNode<'_>> {
    let line = line.trim_start();
    let (removed, line) = match line.split_at_checked(2) {
        Some(("- ", rest)) => (true, rest),
        Some(("+ " | "~ ", rest)) => (false, rest),
        _ => (false, line),
    };
    if !line.starts_with('[') {
        return None;
    }
    let (reference, rest) = line.split_once(' ')?;
    if removed {
        // Its name needn't be read: it names nothing now.
        return Some(OutlineNode {
            removed,
            reference,
            role: "",
            name: String::new(),
            offscreen: false,
        });
    }
    let (role, quoted) = rest.split_once(" \"")?;
    // The name, with the outline's `\"` and `\\` escapes undone.
    let mut name = String::new();
    let mut chars = quoted.chars();
    loop {
        match chars.next()? {
            '"' => break,
            '\\' => name.push(chars.next()?),
            c => name.push(c),
        }
    }
    // The state words come before any ` = "value"`.
    let rest: String = chars.collect();
    let words = rest.split(" = ").next().unwrap_or_default();
    let offscreen = words.split_whitespace().any(|w| w == "offscreen");
    Some(OutlineNode {
        removed,
        reference,
        role,
        name,
        offscreen,
    })
}

/// True when the text loop showed a node called `name` on screen: its
/// newest line (the diffs since the last whole outline, newest first, then
/// that outline) doesn't say `offscreen`, and no later turn removed it.
#[cfg(feature = "test-hooks")]
fn turns_show(turns: &[Turn], name: &str) -> bool {
    let last = turns
        .iter()
        .rposition(|t| matches!(t, Turn::Outline(_)))
        .unwrap_or(0);
    let mut gone: std::collections::HashSet<String> = std::collections::HashSet::new();
    for t in turns[last..].iter().rev() {
        let text = match t {
            Turn::Outline(o) => o,
            Turn::Step { diff, .. } => diff,
            // Which sites the turns after it show: no outline lines.
            Turn::Sites(_) => continue,
        };
        let lines: Vec<OutlineNode> = text.lines().filter_map(outline_node).collect();
        if let Some(n) = lines
            .iter()
            .find(|n| !n.removed && !gone.contains(n.reference) && n.name == name)
        {
            return !n.offscreen;
        }
        gone.extend(
            lines
                .iter()
                .filter(|n| n.removed)
                .map(|n| n.reference.to_string()),
        );
    }
    false
}

/// The ref of the node called `name` (with one of `roles`, when given) in
/// what the text loop showed: the lines changed since the last whole
/// outline, newest first, then that outline. A node a later turn removed
/// names nothing.
#[cfg(feature = "test-hooks")]
fn turns_ref(turns: &[Turn], name: &str, roles: Option<&[String]>) -> Option<String> {
    let last = turns
        .iter()
        .rposition(|t| matches!(t, Turn::Outline(_)))
        .unwrap_or(0);
    let mut gone: std::collections::HashSet<String> = std::collections::HashSet::new();
    for t in turns[last..].iter().rev() {
        let text = match t {
            Turn::Outline(o) => o,
            Turn::Step { diff, .. } => diff,
            // Which sites the turns after it show: no outline lines.
            Turn::Sites(_) => continue,
        };
        let lines: Vec<OutlineNode> = text.lines().filter_map(outline_node).collect();
        if let Some(n) = lines.iter().find(|n| {
            !n.removed
                && !gone.contains(n.reference)
                && n.name == name
                && roles.is_none_or(|rs| rs.iter().any(|x| x == n.role))
        }) {
            return Some(n.reference.to_string());
        }
        gone.extend(
            lines
                .iter()
                .filter(|n| n.removed)
                .map(|n| n.reference.to_string()),
        );
    }
    None
}

/// Turns `element_name` / `node_name` (and `role`) in `args` into
/// `element` / `node`, from the text loop's turns.
#[cfg(feature = "test-hooks")]
fn resolve_turn_names(args: &mut Value, turns: &[Turn]) -> Result<(), String> {
    let roles = script_roles(args);
    for (by_name, field) in [("element_name", "element"), ("node_name", "node")] {
        let Some(name) = args
            .get(by_name)
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let r = turns_ref(turns, &name, roles.as_deref()).ok_or_else(|| {
            format!("script: \"{name}\" is not in the outline the model was shown")
        })?;
        if let Some(obj) = args.as_object_mut() {
            obj.remove(by_name);
            obj.remove("role");
            obj.insert(field.into(), Value::String(r));
        }
    }
    Ok(())
}

/// Turns `element_name` (and `role`) in `args` into `element`.
#[cfg(feature = "test-hooks")]
fn resolve_names(args: &mut Value, outline: &str) -> Result<(), String> {
    let Some(name) = args
        .get("element_name")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return Ok(());
    };
    let role = args.get("role").and_then(Value::as_str).map(str::to_string);
    let id = outline_id(outline, &name, role.as_deref())
        .ok_or_else(|| format!("script: \"{name}\" is not in the outline the model was shown"))?;
    if let Some(obj) = args.as_object_mut() {
        obj.remove("element_name");
        obj.remove("role");
        obj.insert("element".into(), Value::String(id));
    }
    Ok(())
}

#[cfg(feature = "test-hooks")]
#[async_trait]
impl pikko_agent::computer::VisionModel for ScriptedVision {
    async fn next_action(
        &self,
        _goal: &str,
        screenshot_png: &[u8],
        outline: &str,
        history: &[String],
    ) -> Result<(String, Value), ModelError> {
        self.looks.dump_picture(screenshot_png);
        self.looks.dump_outline(outline);
        self.looks.dump_history(history);
        let (tool, mut args) = self
            .next_step(|name| outline_id(outline, name, None).is_some())
            .await?;
        if let Some(refused) = self.not_offered(&tool) {
            return Ok(refused);
        }
        match resolve_names(&mut args, outline) {
            Ok(()) => Ok((tool, args)),
            Err(reason) => Ok((
                "computer__session__give_up".into(),
                serde_json::json!({ "reason": reason }),
            )),
        }
    }

    async fn next_action_turns(
        &self,
        goal: &str,
        turns: &[Turn],
        picture: Option<&[u8]>,
    ) -> Result<(String, Value), ModelError> {
        if let Some(png) = picture {
            self.looks.dump_picture(png);
        }
        self.looks.dump_outline(&turns_text(goal, turns));
        let (tool, mut args) = self.next_step(|name| turns_show(turns, name)).await?;
        if let Some(refused) = self.not_offered(&tool) {
            return Ok(refused);
        }
        match resolve_turn_names(&mut args, turns) {
            Ok(()) => Ok((tool, args)),
            Err(reason) => Ok((
                "computer__session__give_up".into(),
                serde_json::json!({ "reason": reason }),
            )),
        }
    }

    /// A lesson plays the same script (Task 33): the session, not the
    /// script, keeps it from acting.
    async fn next_lesson_turns(
        &self,
        goal: &str,
        turns: &[Turn],
        picture: Option<&[u8]>,
    ) -> Result<(String, Value), ModelError> {
        pikko_agent::computer::VisionModel::next_action_turns(self, goal, turns, picture).await
    }

    /// The script never says how many tokens it used.
    fn last_usage(&self) -> Option<pikko_agent::model::Usage> {
        None
    }

    async fn describe(&self, screenshot_png: &[u8], outline: &str) -> Result<String, ModelError> {
        self.looks.describe(screenshot_png, outline).await
    }
}

/// The pretend models: as the cloud model (`model`) and as the on-device
/// text model (`local`, `--fake-local-script`). Either one left out is the
/// real route. The "This device only" switch is the real one.
#[cfg(feature = "test-hooks")]
pub struct FakeVisionSource {
    pub handle: pikko_agent::model::VisionHandle,
    pub model: Option<std::sync::Arc<dyn pikko_agent::computer::VisionModel>>,
    pub local: Option<std::sync::Arc<dyn pikko_agent::computer::VisionModel>>,
}

#[cfg(feature = "test-hooks")]
#[async_trait]
impl pikko_agent::computer::service::VisionSource for FakeVisionSource {
    fn device_only(&self) -> bool {
        self.handle.is_device_only()
    }
    async fn cloud_route(
        &self,
    ) -> Result<pikko_agent::model::VisionRoute, pikko_agent::model::VisionSetupError> {
        let Some(model) = &self.model else {
            return self.handle.route(false).await;
        };
        Ok(pikko_agent::model::VisionRoute {
            model: model.clone(),
            budget: std::sync::Arc::new(pikko_agent::computer::NoBudget),
            used: pikko_agent::model::Used::Cloud,
        })
    }
    async fn local_route(
        &self,
    ) -> Result<pikko_agent::model::VisionRoute, pikko_agent::model::VisionSetupError> {
        let Some(model) = &self.local else {
            return self.handle.route_local_text().await;
        };
        Ok(pikko_agent::model::VisionRoute {
            model: model.clone(),
            budget: std::sync::Arc::new(pikko_agent::computer::NoBudget),
            used: pikko_agent::model::Used::Local,
        })
    }
}

#[cfg(all(test, feature = "test-hooks"))]
mod scripted_tests {
    use super::*;
    use pikko_agent::computer::VisionModel;
    use serde_json::json;

    const OUTLINE: &str = "e1 label \"Bluetooth\" at 10,10 size 50x20 in \"Practice Settings\"\n\
        e2 switch \"Bluetooth\" at 80,10 size 50x20 in \"Practice Settings\"\n\
        e3 button \"Apply\" at 10,50 size 60x30 in \"Practice Settings\"\n\
        e4 password text \"Password\" at 10,90 size 100x20 in \"Practice Sign in\" [password box]";

    fn vision(script: &str) -> ScriptedVision {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.json");
        fs::write(&file, script).unwrap();
        let looks = FakeVision {
            dump: None,
            text: String::new(),
            delay: Duration::ZERO,
        };
        ScriptedVision::load(&file, looks).unwrap()
    }

    async fn next(v: &ScriptedVision) -> (String, Value) {
        v.next_action("goal", b"", OUTLINE, &[]).await.unwrap()
    }

    #[tokio::test]
    async fn element_name_becomes_the_outline_id() {
        let v = vision(r#"[{"tool":"computer__pointer__click","args":{"element_name":"Apply"}}]"#);
        let (tool, args) = next(&v).await;
        assert_eq!(tool, "computer__pointer__click");
        assert_eq!(args, json!({"element": "e3"}));
    }

    #[tokio::test]
    async fn role_picks_between_same_named_elements() {
        let v = vision(
            r#"[{"tool":"computer__pointer__click","args":{"element_name":"Bluetooth","role":"switch"}},
                {"tool":"computer__pointer__click","args":{"element_name":"Password","role":"password text"}}]"#,
        );
        assert_eq!(next(&v).await.1, json!({"element": "e2"}));
        assert_eq!(next(&v).await.1, json!({"element": "e4"}));
    }

    #[tokio::test]
    async fn a_name_not_on_screen_gives_up_in_words() {
        let v = vision(
            r#"[{"tool":"computer__pointer__click","args":{"element_name":"Delete all files"}}]"#,
        );
        let (tool, args) = next(&v).await;
        assert_eq!(tool, "computer__session__give_up");
        assert!(
            args["reason"]
                .as_str()
                .unwrap()
                .contains("Delete all files"),
            "{args}"
        );
    }

    #[tokio::test]
    async fn repeat_plays_a_step_that_many_times_then_the_script_runs_out() {
        let v = vision(r#"[{"tool":"computer__screen__look","repeat":3}]"#);
        for _ in 0..3 {
            assert_eq!(next(&v).await.0, "computer__screen__look");
        }
        assert!(v.next_action("g", b"", OUTLINE, &[]).await.is_err());
    }

    #[tokio::test]
    async fn until_stops_a_repeat_once_the_name_shows() {
        let script = r#"[{"tool":"computer__pointer__scroll","args":{"direction":"down","amount":3},"repeat":5,"until":"Apply"},
                         {"tool":"computer__session__done","args":{"summary":"ok"}}]"#;
        // Shown from the start: the scroll is never played.
        let v = vision(script);
        assert_eq!(next(&v).await.0, "computer__session__done");
        // Never shown: played its 5 times, then the script goes on.
        let v = vision(script);
        let hidden = "e9 button \"Other\" at 1,1 size 1x1 in \"W\"";
        for _ in 0..5 {
            let (tool, _) = v.next_action("g", b"", hidden, &[]).await.unwrap();
            assert_eq!(tool, "computer__pointer__scroll");
        }
        let (tool, _) = v.next_action("g", b"", hidden, &[]).await.unwrap();
        assert_eq!(tool, "computer__session__done");
        // In the text loop too.
        let v = vision(script);
        assert_eq!(
            next_turns(&v, &outline_turn()).await.0,
            "computer__session__done"
        );
    }

    #[tokio::test]
    async fn until_waits_while_the_name_is_offscreen() {
        // Task 8's list-150 on the PAP path: the goal keeps "Item 150" in
        // the outline before it is on screen; the scroll goes on until a
        // line shows it on screen, then the click names it.
        let script = r#"[{"tool":"computer__pointer__scroll","args":{"direction":"down","amount":3},"repeat":5,"until":"Item 150"},
                         {"tool":"computer__pointer__click","args":{"element_name":"Item 150"}}]"#;
        let v = vision(script);
        let off = vec![Turn::Outline(
            "[desktop] desktop\n  [#2] list\n    [#5] label \"Item 150\" offscreen".into(),
        )];
        assert_eq!(next_turns(&v, &off).await.0, "computer__pointer__scroll");
        let mut on = off.clone();
        on.push(Turn::Step {
            did: "Scrolled down 3".into(),
            diff: "~ [#5] label \"Item 150\"".into(),
        });
        let (tool, args) = next_turns(&v, &on).await;
        assert_eq!(tool, "computer__pointer__click");
        assert_eq!(args, json!({"element": "[#5]"}));
    }

    #[tokio::test]
    async fn a_step_delay_holds_each_model_call() {
        let v = vision(r#"[{"tool":"computer__screen__look","repeat":2}]"#)
            .with_step_delay(Duration::from_millis(60));
        let t0 = std::time::Instant::now();
        next(&v).await;
        next(&v).await;
        assert!(
            t0.elapsed() >= Duration::from_millis(120),
            "{:?}",
            t0.elapsed()
        );
        let quick = vision(r#"[{"tool":"computer__screen__look"}]"#);
        let t0 = std::time::Instant::now();
        next(&quick).await;
        assert!(t0.elapsed() < Duration::from_millis(60));
    }

    #[tokio::test]
    async fn plain_args_pass_through_untouched() {
        let v = vision(
            r#"[{"tool":"computer__keyboard__type","args":{"text":"hi"}},{"tool":"computer__session__done","args":{"summary":"ok"}}]"#,
        );
        assert_eq!(
            next(&v).await,
            ("computer__keyboard__type".into(), json!({"text": "hi"}))
        );
        assert_eq!(next(&v).await.0, "computer__session__done");
    }

    // ---- the text loop (F27)

    const OUTLINE_PAP: &str = "[desktop] desktop\n  \
        [window.org.pikkoos.CcPractice] window \"Practice Settings\"\n    \
        [#7] label \"Bluetooth\"\n    \
        [#8] switch \"Bluetooth\" focused\n    \
        [#9] button \"Apply\"\n    \
        [#10] text field \"Say \\\"hi\\\"\" = \"x\"\n  \
        … 3 more items in [#2]";

    fn outline_turn() -> Vec<Turn> {
        vec![Turn::Outline(OUTLINE_PAP.into())]
    }

    async fn next_turns(v: &ScriptedVision, turns: &[Turn]) -> (String, Value) {
        v.next_action_turns("goal", turns, None).await.unwrap()
    }

    #[tokio::test]
    async fn the_text_loop_plays_the_same_script_with_refs() {
        let v = vision(
            r#"[{"tool":"computer__pointer__click","args":{"element_name":"Bluetooth","role":["check box","switch"]}},
                {"tool":"computer__node__act","args":{"node_name":"Apply","action":"press"}},
                {"tool":"computer__pointer__click","args":{"element_name":"Say \"hi\""}},
                {"tool":"computer__pointer__click","args":{"element_name":"Bluetooth"}},
                {"tool":"computer__session__done","args":{"summary":"ok"}}]"#,
        );
        let t = outline_turn();
        assert_eq!(
            next_turns(&v, &t).await,
            (
                "computer__pointer__click".into(),
                json!({"element": "[#8]"})
            )
        );
        assert_eq!(
            next_turns(&v, &t).await,
            (
                "computer__node__act".into(),
                json!({"node": "[#9]", "action": "press"})
            )
        );
        assert_eq!(next_turns(&v, &t).await.1, json!({"element": "[#10]"}));
        assert_eq!(
            next_turns(&v, &t).await.1,
            json!({"element": "[#7]"}),
            "no role: the first"
        );
        assert_eq!(next_turns(&v, &t).await.0, "computer__session__done");
        assert!(v.next_action_turns("g", &t, None).await.is_err(), "the end");
        assert_eq!(v.last_usage(), None);
    }

    #[tokio::test]
    async fn the_newest_line_names_a_node_and_a_removed_one_nothing() {
        let v = vision(
            r#"[{"tool":"computer__pointer__click","args":{"element_name":"Item 150"}},
                {"tool":"computer__pointer__click","args":{"element_name":"Apply"}}]"#,
        );
        let mut turns = outline_turn();
        turns.push(Turn::Step {
            did: "Scrolled".into(),
            diff: "+ [#40] list item \"Item 150\"\n- [#9] button \"Apply\"".into(),
        });
        turns.push(Turn::Step {
            did: "Scrolled".into(),
            diff: "~ [#41] list item \"Item 150\" selected".into(),
        });
        assert_eq!(next_turns(&v, &turns).await.1, json!({"element": "[#41]"}));
        // Apply was removed after the outline: it names nothing.
        let (tool, args) = next_turns(&v, &turns).await;
        assert_eq!(tool, "computer__session__give_up", "{args}");
    }

    #[tokio::test]
    async fn a_name_the_text_loop_never_showed_gives_up_in_words() {
        let v = vision(
            r#"[{"tool":"computer__pointer__click","args":{"element_name":"Bluetooth","role":"button"}}]"#,
        );
        let (tool, args) = next_turns(&v, &outline_turn()).await;
        assert_eq!(tool, "computer__session__give_up");
        assert!(
            args["reason"].as_str().unwrap().contains("Bluetooth"),
            "{args}"
        );
    }

    #[tokio::test]
    async fn the_turns_the_model_read_are_dumped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.json");
        fs::write(&file, r#"[{"tool":"computer__screen__look"}]"#).unwrap();
        let dump = dir.path().join("dump");
        let looks = FakeVision {
            dump: Some(dump.clone()),
            text: String::new(),
            delay: Duration::ZERO,
        };
        let v = ScriptedVision::load(&file, looks).unwrap();
        v.next_action_turns("Turn Bluetooth on", &outline_turn(), Some(b"PNG"))
            .await
            .unwrap();
        let text = fs::read_to_string(dump.join("outline.txt")).unwrap();
        assert!(text.contains("Goal: Turn Bluetooth on"), "{text}");
        assert!(text.contains("[#8] switch"), "{text}");
        assert_eq!(fs::read(dump.join("last.png")).unwrap(), b"PNG");
    }

    // ---- the on-device model (--fake-local-script, Task 39)

    #[tokio::test]
    async fn the_on_device_script_plays_only_the_on_device_tools() {
        let v = vision(
            r#"[{"tool":"computer__node__act","args":{"node_name":"Apply","action":"press"}},
                {"tool":"computer__pointer__click","args":{"element_name":"Apply"}},
                {"tool":"computer__screen__look"},
                {"tool":"computer__session__done","args":{"summary":"ok"}}]"#,
        )
        .on_device();
        let t = outline_turn();
        assert_eq!(
            next_turns(&v, &t).await,
            (
                "computer__node__act".into(),
                json!({"node": "[#9]", "action": "press"})
            )
        );
        // A click by point and a look need a picture: the on-device model
        // is never offered them, so the script can't play them.
        for tool in ["computer__pointer__click", "computer__screen__look"] {
            let (got, args) = next_turns(&v, &t).await;
            assert_eq!(got, "computer__session__give_up", "{tool}: {args}");
            assert!(
                args["reason"].as_str().unwrap().contains(tool),
                "{tool}: {args}"
            );
        }
        assert_eq!(next_turns(&v, &t).await.0, "computer__session__done");
    }

    fn chooser_handle(dir: &Path) -> pikko_agent::model::VisionHandle {
        pikko_agent::model::ModelChooser::new(
            std::sync::Arc::new(FakeLocal),
            "http://127.0.0.1:9/v1".into(),
            "fake/cloud".into(),
            std::sync::Arc::new(pikko_agent::secrets::MemoryStore::default()),
            std::sync::Arc::new(pikko_agent::model::SpendTracker::new(5.0)),
        )
        .with_models_file(dir.join("models.toml"))
        .vision_handle()
    }

    #[tokio::test]
    async fn a_local_script_is_the_on_device_route() {
        use pikko_agent::computer::service::VisionSource;
        let dir = tempfile::tempdir().unwrap();
        let source = FakeVisionSource {
            handle: chooser_handle(dir.path()),
            model: None,
            local: Some(std::sync::Arc::new(
                vision(r#"[{"tool":"computer__session__done","args":{"summary":"ok"}}]"#)
                    .on_device(),
            )),
        };
        let route = source.local_route().await.unwrap();
        assert_eq!(route.used, pikko_agent::model::Used::Local);
        let (tool, _) = route
            .model
            .next_action_turns("g", &outline_turn(), None)
            .await
            .unwrap();
        assert_eq!(tool, "computer__session__done");
    }

    #[tokio::test]
    async fn without_a_local_script_the_real_on_device_route_answers() {
        use pikko_agent::computer::service::VisionSource;
        let dir = tempfile::tempdir().unwrap();
        let source = FakeVisionSource {
            handle: chooser_handle(dir.path()),
            model: Some(std::sync::Arc::new(vision("[]"))),
            local: None,
        };
        // No local_agent_model in models.toml: the real route's own words.
        let err = source.local_route().await.err().unwrap().to_string();
        assert!(err.contains("pikko models set local_agent_model"), "{err}");
        // The cloud stays the pretend one.
        assert_eq!(
            source.cloud_route().await.unwrap().used,
            pikko_agent::model::Used::Cloud
        );
    }

    #[tokio::test]
    async fn the_picture_the_model_saw_is_dumped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.json");
        fs::write(&file, r#"[{"tool":"computer__screen__look"}]"#).unwrap();
        let dump = dir.path().join("dump");
        let looks = FakeVision {
            dump: Some(dump.clone()),
            text: String::new(),
            delay: Duration::ZERO,
        };
        let v = ScriptedVision::load(&file, looks).unwrap();
        v.next_action("g", b"PNGBYTES", OUTLINE, &[]).await.unwrap();
        assert_eq!(fs::read(dump.join("last.png")).unwrap(), b"PNGBYTES");
    }
}

/// The standing jobs' and the suggestions' clock for a test: the time is
/// the number in `PIKKO_TEST_NOW_FILE` (unix seconds) while that file reads
/// as one, the real time otherwise; the offset is UTC's. Only `--fake-system`
/// in a debug build reads it, so a test can move the date across days.
pub struct FileClock {
    path: std::path::PathBuf,
}

impl FileClock {
    pub fn from_env() -> Option<FileClock> {
        if !cfg!(debug_assertions) {
            return None;
        }
        let path = std::env::var_os("PIKKO_TEST_NOW_FILE").filter(|p| !p.is_empty())?;
        Some(FileClock { path: path.into() })
    }
}

impl pikko_agent::standing::Clock for FileClock {
    fn now_unix(&self) -> i64 {
        fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok())
            .unwrap_or_else(|| pikko_agent::standing::SystemClock.now_unix())
    }

    fn utc_offset(&self, _unix: i64) -> i64 {
        0
    }
}
