//! `docs.starter_kit`: the kit card and its yes. Only the setup flow submits
//! it; a model is never offered it. It always asks first (it has no tier of
//! its own, so the default holds), and its files are one change that Undo
//! removes.

use std::path::PathBuf;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use super::details::{Details, Found, MAX_FROM_CHARS, clean};
use super::kit::{Kit, kit_by_id};
use super::{fill, site};
use crate::text::strip_control;
use crate::tool::{ActionPlan, Outcome, Tool, ToolError};
use crate::tools::docs::{file_stem, write_new};

pub const STARTER_KIT: &str = "docs.starter_kit";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    kit: String,
    #[serde(default)]
    site: Option<String>,
    #[serde(default)]
    details: Details,
}

fn bad(msg: &str) -> ToolError {
    ToolError::BadArgs(msg.into())
}

fn check_found(f: &Option<Found>) -> Result<(), ToolError> {
    let Some(f) = f else { return Ok(()) };
    let from_ok = !f.from.is_empty()
        && f.from.chars().count() <= MAX_FROM_CHARS
        && strip_control(&f.from, false) == f.from;
    if clean(&f.value).as_deref() != Some(f.value.as_str()) || !from_ok {
        return Err(bad("A business detail must be one short line."));
    }
    Ok(())
}

fn parse(args: &Value) -> Result<(&'static Kit, Args), ToolError> {
    let a: Args = serde_json::from_value(args.clone())
        .map_err(|_| bad("I need a starter kit and the business's details."))?;
    let kit = kit_by_id(&a.kit).ok_or_else(|| bad("I don't have that starter kit."))?;
    if let Some(s) = &a.site {
        site::parse_site(s).map_err(|_| bad("That isn't a website's address."))?;
    }
    let d = &a.details;
    for f in [&d.name, &d.address, &d.phone, &d.email] {
        check_found(f)?;
    }
    Ok((kit, a))
}

fn has_any(d: &Details) -> bool {
    [&d.name, &d.address, &d.phone, &d.email]
        .iter()
        .any(|f| f.is_some())
}

pub struct StarterKit {
    home: PathBuf,
}

impl StarterKit {
    pub fn new(home: PathBuf) -> Self {
        StarterKit { home }
    }
}

/// Registers `docs.starter_kit`, writing into `home`'s Documents folder.
pub fn register(reg: &mut crate::tool::Registry, home: PathBuf) {
    reg.register(Box::new(StarterKit::new(home)));
}

#[async_trait]
impl Tool for StarterKit {
    fn name(&self) -> &'static str {
        STARTER_KIT
    }
    fn action(&self) -> &'static str {
        STARTER_KIT
    }
    fn for_model(&self) -> bool {
        false
    }
    fn description(&self) -> &'static str {
        "Set up a business starter kit's templates in the Documents folder."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["kit"],
            "properties": {
                "kit": {"type": "string"},
                "site": {"type": "string"},
                "details": {"type": "object"}
            }
        })
    }

    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let (kit, a) = parse(args)?;
        let d = &a.details;
        let summary = match &d.name {
            Some(n) => format!("{}: a starter kit for {}", n.value, kit.described),
            None => format!("A starter kit for {}", kit.described),
        };
        let mut details = Vec::new();
        for (what, f) in [
            ("Name", &d.name),
            ("Address", &d.address),
            ("Phone", &d.phone),
            ("Email", &d.email),
        ] {
            if let Some(f) = f {
                details.push(format!("{what}: {} (from {})", f.value, f.from));
            }
        }
        if !has_any(d) {
            details.push(
                "I don't have your business's details, so the templates keep their highlighted blanks."
                    .into(),
            );
        }
        for t in &kit.templates {
            let with = if t.fill && has_any(d) {
                ", with your details"
            } else {
                ""
            };
            details.push(format!("Make “{}” in Documents{with}", t.title));
        }
        Ok(ActionPlan {
            action: STARTER_KIT.into(),
            summary,
            details,
            needs_undo: false,
            approve_label: Some("Set these up".into()),
        })
    }

    async fn apply(&self, _plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let (kit, a) = parse(args)?;
        let mut made = Vec::new();
        for t in &kit.templates {
            let saved = fill::make(t, &a.details)
                .and_then(|c| pikko_doc::save(&c).ok().map(|b| (c.kind, b)));
            let Some((kind, bytes)) = saved else {
                remove_all(&made);
                return Err(ToolError::Failed(format!("I couldn't make “{}”.", t.title)));
            };
            let dir = self.home.join("Documents");
            let stem = file_stem(&t.title);
            let wrote = tokio::task::spawn_blocking(move || {
                write_new(&dir, &stem, kind.extension(), &bytes)
            })
            .await;
            match wrote {
                Ok(Ok(path)) => made.push(path),
                _ => {
                    remove_all(&made);
                    return Err(ToolError::Failed(
                        "I couldn't save the starter kit in your Documents folder.".into(),
                    ));
                }
            }
        }
        let titles: Vec<&str> = kit.templates.iter().map(|t| t.title.as_str()).collect();
        let list = match titles.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => titles.join(""),
        };
        Ok(Outcome::Done {
            message: format!("I set up your starter kit in Documents: {list}."),
            result: Some(json!({ "paths": made })),
        })
    }
}

fn remove_all(paths: &[PathBuf]) {
    for p in paths {
        let _ = std::fs::remove_file(p);
    }
}
