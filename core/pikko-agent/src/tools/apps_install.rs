//! `apps.install`, `apps.update` and `apps.uninstall`: apps from Ubuntu, the Snap Store or Flathub.
//!
//! The source and id are checked by `AppRef::parse` before anything else, and the
//! helper is only ever given the parsed value. One approval covers everything the
//! install needs, including the Snap service on a first Snap install. Nothing is
//! recorded as a change unless the app really was installed (or removed).

use std::sync::Arc;

use async_trait::async_trait;
use pikko_appsrc::{AppRef, Level, Pin, Source, SourceError, UpdatePlan};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::appsrc_runner::AppSourceRunner;
use crate::text::strip_control;
use crate::tool::{ActionPlan, Outcome, Registry, Tool, ToolError};

pub fn register(reg: &mut Registry, runner: Arc<dyn AppSourceRunner>) {
    reg.register(Box::new(AppsInstall {
        runner: runner.clone(),
    }));
    reg.register(Box::new(AppsUpdate {
        runner: runner.clone(),
    }));
    reg.register(Box::new(AppsUninstall { runner }));
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    source: String,
    id: String,
}

fn parse(args: &Value) -> Result<AppRef, ToolError> {
    let a: Args = serde_json::from_value(args.clone()).map_err(|_| {
        ToolError::BadArgs("I need to know which app, and where it comes from.".into())
    })?;
    let source = match a.source.as_str() {
        "apt" => Source::Apt,
        "snap" => Source::Snap,
        "flatpak" => Source::Flatpak,
        _ => {
            return Err(ToolError::BadArgs(
                "I can get apps from Ubuntu, the Snap Store or Flathub.".into(),
            ));
        }
    };
    AppRef::parse(source, &a.id).map_err(|_| ToolError::BadArgs("I can't find that app.".into()))
}

fn source_word(s: Source) -> &'static str {
    match s {
        Source::Apt => "apt",
        Source::Snap => "snap",
        Source::Flatpak => "flatpak",
    }
}

fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["source", "id"],
        "properties": {
            "source": {"type": "string", "enum": ["apt", "snap", "flatpak"]},
            "id": {"type": "string", "minLength": 1, "maxLength": 200}
        }
    })
}

/// Plain words for a failure. `installing` picks the wording that fits.
pub(crate) fn words(e: &SourceError, installing: bool) -> String {
    if installing {
        words_for(e, "nothing was installed", true)
    } else {
        words_for(e, "nothing was removed", false)
    }
}

fn update_words(e: &SourceError) -> String {
    words_for(e, "nothing was changed", true)
}

fn words_for(e: &SourceError, nothing: &str, downloads: bool) -> String {
    match e {
        SourceError::Offline => {
            format!("You're offline, so {nothing}. Connect to the internet and try again.")
        }
        SourceError::Denied => format!("The password window was closed, so {nothing}."),
        SourceError::Busy => {
            "Another update is running. Please wait for it to finish, then try again.".into()
        }
        SourceError::DiskFull => format!(
            "There isn't enough space on this computer, so {nothing}. Free some space and try again."
        ),
        SourceError::Interrupted if downloads => {
            format!("The download stopped, so {nothing}. Please try again.")
        }
        SourceError::Interrupted => "That stopped part way. Please try again.".into(),
        SourceError::NotFound => "I can't find that app.".into(),
        other => other.to_string(),
    }
}

fn size_words(bytes: u64) -> String {
    const MB: u64 = 1_000_000;
    if bytes < MB {
        "less than 1 MB".into()
    } else if (bytes + MB / 2) / MB < 1000 {
        format!("{} MB", (bytes + MB / 2) / MB)
    } else {
        format!("{:.1} GB", bytes as f64 / 1e9)
    }
}

fn from_line(s: Source) -> String {
    format!("From: {}", s.label())
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ToolError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ToolError::Failed("The work was interrupted.".into()))
}

/// The name shown on the card, which the plan put after `prefix`.
fn name_in<'a>(plan: &'a ActionPlan, prefix: &str, id: &'a str) -> &'a str {
    plan.summary
        .strip_prefix(prefix)
        .filter(|n| !n.is_empty())
        .unwrap_or(id)
}

fn level_rank(l: Level) -> u8 {
    match l {
        Level::Strong => 0,
        Level::Notice => 1,
        Level::Info => 2,
    }
}

// ----------------------------------------------------------------- install

/// Why a plan stopped before there was a card to show.
enum Early {
    Installed(String),
    Failed(String),
}

pub struct AppsInstall {
    runner: Arc<dyn AppSourceRunner>,
}

#[async_trait]
impl Tool for AppsInstall {
    fn name(&self) -> &'static str {
        "apps.install"
    }
    fn action(&self) -> &'static str {
        "apps.install"
    }
    fn description(&self) -> &'static str {
        "Install an app from Ubuntu (apt), the Snap Store (snap) or Flathub (flatpak), by its id."
    }
    fn schema(&self) -> Value {
        schema()
    }

    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let app = parse(args)?;
        let runner = self.runner.clone();
        let asked = app.clone();
        let found = blocking(move || {
            // A list that can't be read just means we don't know yet.
            if let Ok(list) = runner.installed()
                && let Some(have) = list.into_iter().find(|i| i.app == asked)
            {
                return Err(Early::Installed(have.name));
            }
            let plan = runner
                .plan(&asked)
                .map_err(|e| Early::Failed(words(&e, true)))?;
            // The Snap service's own size, so the card can name it.
            let snapd = if plan.needs_snapd {
                runner
                    .plan(&AppRef {
                        source: Source::Apt,
                        id: "snapd".into(),
                    })
                    .ok()
                    .map(|p| p.download_size)
            } else {
                None
            };
            Ok((plan, snapd))
        })
        .await?;
        let (plan, snapd) = match found {
            Ok(r) => r,
            Err(Early::Failed(m)) => return Err(ToolError::Failed(m)),
            Err(Early::Installed(name)) => {
                return Err(ToolError::Failed(format!(
                    "{} is already installed.",
                    strip_control(&name, false)
                )));
            }
        };
        let name = strip_control(&plan.name, false);
        let mut details = vec![from_line(app.source)];
        if plan.needs_snapd {
            details.push(match snapd {
                Some(n) => format!(
                    "First this installs the Snap service (about {})",
                    size_words(n)
                ),
                None => "First this installs the Snap service".into(),
            });
        }
        details.push(format!("Download: {}", size_words(plan.download_size)));
        let mut perms = plan.permissions.clone();
        perms.sort_by_key(|p| level_rank(p.level));
        details.extend(perms.into_iter().map(|p| strip_control(&p.words, false)));
        Ok(ActionPlan {
            action: "apps.install".into(),
            summary: format!("Install {name}"),
            details,
            needs_undo: true,
            approve_label: Some(format!("Install {name}")),
        })
    }

    async fn apply(&self, plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let app = parse(args)?;
        let name = name_in(plan, "Install ", &app.id).to_string();
        let runner = self.runner.clone();
        let target = app.clone();
        let res = blocking(move || runner.install(&target, &mut |_| {})).await?;
        match res {
            Ok(()) => Ok(Outcome::Done {
                message: format!("Installed {name}."),
                result: Some(
                    json!({"source": source_word(app.source), "id": app.id, "name": name}),
                ),
            }),
            Err(e) => Ok(Outcome::Refused {
                message: words(&e, true),
            }),
        }
    }
}

// ------------------------------------------------------------------ update

/// Gets one exact newer version of one installed app: the one the question was
/// about. The card says everything that version may do and the one here may
/// not. If that version is gone, or what would be installed differs from what
/// was shown, nothing is installed and the person is asked anew. There is no
/// way back to the old version, and it says so; that also means it always asks.
pub struct AppsUpdate {
    runner: Arc<dyn AppSourceRunner>,
}

#[async_trait]
impl Tool for AppsUpdate {
    fn name(&self) -> &'static str {
        "apps.update"
    }
    fn action(&self) -> &'static str {
        "apps.update"
    }
    fn irreversible(&self) -> bool {
        true
    }
    fn description(&self) -> &'static str {
        "Update one installed app from Flathub (flatpak) to its newest version. Ubuntu and the Snap service update their own apps."
    }
    fn schema(&self) -> Value {
        schema()
    }

    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        Ok(self.plan_pinned(args).await?.0)
    }

    /// Without its pin there is no telling which version the yes was for.
    async fn apply(&self, _plan: &ActionPlan, _args: &Value) -> Result<Outcome, ToolError> {
        Ok(Outcome::Refused {
            message: update_words(&SourceError::Changed),
        })
    }

    async fn plan_pinned(&self, args: &Value) -> Result<(ActionPlan, Option<String>), ToolError> {
        let app = parse(args)?;
        let runner = self.runner.clone();
        let asked = app.clone();
        let UpdatePlan { plan, pin } = blocking(move || runner.plan_update(&asked))
            .await?
            .map_err(|e| ToolError::Failed(update_words(&e)))?;
        let name = strip_control(&plan.name, false);
        let mut details = vec![
            from_line(app.source),
            format!("Download: {}", size_words(plan.download_size)),
        ];
        let mut perms = plan.permissions;
        perms.sort_by_key(|p| level_rank(p.level));
        if perms.is_empty() {
            details.push("It can do the same things as before".into());
        }
        details.extend(
            perms
                .into_iter()
                .map(|p| format!("New: {}", strip_control(&p.words, false))),
        );
        let card = ActionPlan {
            action: "apps.update".into(),
            summary: format!("Update {name}. This can't be undone."),
            details,
            needs_undo: false,
            approve_label: Some(format!("Update {name}")),
        };
        Ok((card, Some(pin.to_string())))
    }

    async fn apply_pinned(
        &self,
        plan: &ActionPlan,
        args: &Value,
        pin: Option<&str>,
    ) -> Result<Outcome, ToolError> {
        let app = parse(args)?;
        let Some(pin) = pin.and_then(Pin::parse) else {
            return self.apply(plan, args).await;
        };
        let label = plan.approve_label.as_deref().unwrap_or("");
        let name = label.strip_prefix("Update ").unwrap_or(&app.id).to_string();
        let runner = self.runner.clone();
        let target = app.clone();
        let res = blocking(move || runner.update(&target, &pin, &mut |_| {})).await?;
        match res {
            Ok(()) => Ok(Outcome::Done {
                message: format!("Updated {name}."),
                result: Some(
                    json!({"source": source_word(app.source), "id": app.id, "name": name}),
                ),
            }),
            Err(e) => Ok(Outcome::Refused {
                message: update_words(&e),
            }),
        }
    }
}

// --------------------------------------------------------------- uninstall

pub struct AppsUninstall {
    runner: Arc<dyn AppSourceRunner>,
}

#[async_trait]
impl Tool for AppsUninstall {
    fn name(&self) -> &'static str {
        "apps.uninstall"
    }
    fn action(&self) -> &'static str {
        "apps.uninstall"
    }
    fn description(&self) -> &'static str {
        "Remove an installed app that came from Ubuntu (apt), the Snap Store (snap) or Flathub (flatpak)."
    }
    fn schema(&self) -> Value {
        schema()
    }

    async fn plan(&self, args: &Value) -> Result<ActionPlan, ToolError> {
        let app = parse(args)?;
        let runner = self.runner.clone();
        let asked = app.clone();
        let list = blocking(move || runner.installed()).await?;
        let list = list.map_err(|e| ToolError::Failed(words(&e, false)))?;
        let have = list
            .into_iter()
            .find(|i| i.app == asked)
            .ok_or_else(|| ToolError::Failed("That app isn't installed.".into()))?;
        let name = strip_control(&have.name, false);
        let mut details = vec![from_line(app.source)];
        details.push(
            match app.source {
                Source::Apt => "Programs it needed are kept. Your settings files are kept too",
                Source::Snap => {
                    "Your data is saved as a snapshot first. Programs it needed are kept"
                }
                Source::Flatpak => {
                    "Your data for this app stays in your home folder. Programs it needed are kept"
                }
            }
            .into(),
        );
        Ok(ActionPlan {
            action: "apps.uninstall".into(),
            summary: format!("Remove {name}"),
            details,
            needs_undo: true,
            approve_label: Some(format!("Remove {name}")),
        })
    }

    async fn apply(&self, plan: &ActionPlan, args: &Value) -> Result<Outcome, ToolError> {
        let app = parse(args)?;
        let name = name_in(plan, "Remove ", &app.id).to_string();
        let runner = self.runner.clone();
        let target = app.clone();
        let res = blocking(move || runner.uninstall(&target)).await?;
        match res {
            Ok(()) => Ok(Outcome::Done {
                message: format!("Removed {name}."),
                result: Some(
                    json!({"source": source_word(app.source), "id": app.id, "name": name}),
                ),
            }),
            Err(e) => Ok(Outcome::Refused {
                message: words(&e, false),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::size_words;

    #[test]
    fn sizes_move_to_the_next_unit_at_the_boundary() {
        assert_eq!(size_words(999_999), "less than 1 MB");
        assert_eq!(size_words(1_000_000), "1 MB");
        assert_eq!(size_words(999_400_000), "999 MB");
        assert_eq!(size_words(999_600_000), "1.0 GB");
        assert_eq!(size_words(2_500_000_000), "2.5 GB");
    }
}
