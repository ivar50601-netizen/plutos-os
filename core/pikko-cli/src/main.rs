//! `pikko`: a command-line client for the Plutos assistant.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{CommandFactory, Parser, Subcommand};
use pikko_agent::Tier;
use pikko_agent::computer::consent::{GsettingsAccess, ScreenAccess};
use pikko_agent::ipc::{FEATURE_SHOW_ME, Request, Response, Where};
use pikko_agent::paths::{SocketPathError, default_socket};
use pikko_agent::text::strip_control;
use uuid::Uuid;

mod models_cli;
mod out;
mod updates_cmd;

use out::{esay, say};

/// Printed at the end of `pikko --help` and in the man page.
/// Added to the help of `pikko look` and `pikko do`.
const EXIT_THREE: &str = "\
Exit status 3 means it is waiting for your OK. Run the `pikko approve` line it
prints to go ahead.";

const EXIT_STATUS: &str = "\
Exit status:
  0  It worked.
  1  Something went wrong, such as the assistant not running.
  2  The assistant said no to the request, or the command was typed wrong.
  3  `pikko look` or `pikko do` is waiting for your OK. Run the
     `pikko approve` line it prints to go ahead.";

#[derive(Parser)]
#[command(
    name = "pikko",
    version,
    about = "Ask your computer to do things in plain words",
    after_long_help = EXIT_STATUS
)]
struct Cli {
    /// Where the assistant is listening (normally found automatically).
    #[arg(long, global = true, env = "PIKKO_SOCKET")]
    socket: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Ask for something, for example: pikko ask "brightness up"
    Ask {
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
    },
    /// Say yes to something that is waiting for your OK.
    Approve {
        #[arg(value_parser = approval_id)]
        id: Uuid,
        /// Keep the yes (an app's first-use question: "Always").
        #[arg(long)]
        always: bool,
    },
    /// Say no to something that is waiting for your OK.
    Decline {
        #[arg(value_parser = approval_id)]
        id: Uuid,
    },
    /// Put back the last change.
    Undo,
    /// Show what has been done.
    History,
    /// Permanently empty the area where cleaned-up files wait (asks first).
    EmptyStaging,
    /// Turn "This device only" on or off: on means nothing goes to the cloud.
    DeviceOnly { state: OnOff },
    /// Show or change what the assistant may do on its own.
    Tiers {
        #[command(subcommand)]
        action: Option<TierCmd>,
    },
    /// Show whether Plutos updates itself, or turn that on or off.
    Updates {
        #[command(subcommand)]
        action: Option<UpdatesCmd>,
    },
    /// Look at the screen and say what is there.
    #[command(after_long_help = EXIT_THREE)]
    Look {
        /// Only this window.
        #[arg(long)]
        window: Option<String>,
    },
    /// Ask Plutos to do something on the screen, for example: pikko do "open the calculator"
    #[command(after_long_help = EXIT_THREE)]
    Do {
        /// Allow this even while the screen is shared or a call is on.
        #[arg(long)]
        even_while_sharing: bool,
        /// Do it yourself: Plutos points at each step and waits for you to do
        /// it. It never clicks or types.
        #[arg(long)]
        show_me: bool,
        #[arg(required = true, num_args = 1..)]
        goal: Vec<String>,
    },
    /// Stop what Plutos is doing on the screen.
    Stop,
    /// Show what is waiting for your answer.
    Pending {
        /// Print only the ids, one per line.
        #[arg(long)]
        ids: bool,
    },
    /// Let Plutos see and use the screen, or stop it. Without a word: show which.
    ScreenAccess { state: Option<ScreenState> },
    /// See what the assistant sees on the screen.
    Pap {
        #[command(subcommand)]
        action: PapCmd,
    },
    /// Show or choose the model that reads your screen.
    Models {
        #[command(subcommand)]
        action: Option<ModelsCmd>,
    },
    /// Show the services the assistant may use (connectors), or add or remove one.
    Connectors {
        #[command(subcommand)]
        action: Option<ConnectorCmd>,
    },
    /// Print tab completion for your shell, for example:
    /// pikko completions bash > ~/.local/share/bash-completion/completions/pikko
    Completions { shell: CompletionShell },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

impl From<CompletionShell> for clap_complete::Shell {
    fn from(shell: CompletionShell) -> Self {
        match shell {
            CompletionShell::Bash => clap_complete::Shell::Bash,
            CompletionShell::Zsh => clap_complete::Shell::Zsh,
            CompletionShell::Fish => clap_complete::Shell::Fish,
        }
    }
}

#[derive(Subcommand)]
enum ConnectorCmd {
    /// Show each connector and its tools.
    List,
    /// Add a remote MCP server by its address, for example:
    /// pikko connectors add https://example.com/mcp
    Add {
        address: String,
        /// Read the token the service gave you from standard input (it goes
        /// straight to the keyring).
        #[arg(long)]
        token: bool,
    },
    /// Remove a connector, its tools and its saved token.
    Remove { id: String },
    /// Let a connector's tools change things (each change still asks), or
    /// take that back. A new connector may only read.
    AllowChanges { id: String, state: OnOff },
    /// List a connector's tools again and accept what they say now.
    Refresh { id: String },
}

#[derive(Subcommand)]
enum PapCmd {
    /// Print the screen as the assistant reads it, as JSON. Passwords and
    /// private windows are left out. Nothing leaves this computer.
    Dump {
        /// Only the window with this title.
        #[arg(long)]
        window: Option<String>,
    },
}

#[derive(Subcommand)]
enum ModelsCmd {
    /// For example: pikko models set cloud_vision_model <id>
    Set { key: String, id: String },
}

#[derive(Subcommand)]
enum UpdatesCmd {
    /// Show whether automatic updates are on, this version and the last check.
    Status,
    /// Let Plutos install its own updates (the default).
    On,
    /// Stop automatic updates. On Ubuntu this needs: sudo pikko updates off
    Off,
    /// Show or change the update channel (Ubuntu): stable, or testing for builds to try
    /// before a release. Changing it needs: sudo pikko updates channel testing
    Channel {
        /// Leave out to show the channel.
        name: Option<ChannelName>,
    },
    /// Update Plutos right now and say what happened (Ubuntu). Needs: sudo pikko updates now
    Now,
}

#[derive(Clone, clap::ValueEnum)]
enum ChannelName {
    Stable,
    Testing,
}

#[derive(Clone, clap::ValueEnum)]
enum ScreenState {
    On,
    Off,
    Status,
}

#[derive(Clone, clap::ValueEnum)]
enum OnOff {
    On,
    Off,
}

#[derive(Subcommand)]
enum TierCmd {
    /// Confirm your settings after I found them damaged.
    Ok,
    /// For example: pikko tiers set display.brightness asks first
    Set {
        action: String,
        #[arg(required = true, num_args = 1..)]
        tier: Vec<String>,
    },
}

/// An approval id typed by hand, with a plain message when it is wrong.
fn approval_id(s: &str) -> Result<Uuid, String> {
    Uuid::parse_str(s.trim())
        .map_err(|_| "That isn't an approval id. Run pikko pending to see them.".to_string())
}

fn parse_tier(s: &str) -> Option<Tier> {
    let words = s.replace(['-', '_'], " ");
    [Tier::JustDoesIt, Tier::AsksFirst, Tier::Off]
        .into_iter()
        .find(|&tier| tier_words(tier).eq_ignore_ascii_case(&words))
}

fn tier_words(t: Tier) -> &'static str {
    match t {
        Tier::JustDoesIt => "just does it",
        Tier::AsksFirst => "asks first",
        Tier::Off => "off",
        Tier::UserOnly => "only you can do this",
    }
}

fn ago(unix: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    ago_at(unix, now)
}

fn ago_at(unix: u64, now: u64) -> String {
    let secs = now.saturating_sub(unix);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        86_400..=172_799 => "1 day ago".into(),
        _ => format!("{} days ago", secs / 86_400),
    }
}

fn send(socket: &PathBuf, req: &Request) -> Result<Response, String> {
    let unreachable = || "I couldn't reach the assistant. Is it running?".to_string();
    let mut stream = UnixStream::connect(socket).map_err(|_| unreachable())?;
    let mut line = serde_json::to_string(req).map_err(|e| e.to_string())?;
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|_| unreachable())?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|_| unreachable())?;
    serde_json::from_str(&reply).map_err(|_| "I got an answer I couldn't understand.".to_string())
}

/// What an agentd from before `pap_dump` answers to it, and what is said.
const OLD_AGENTD_WORDS: &str = "I didn't understand that request.";
const NEEDS_UPDATE: &str =
    "This version of Plutos can't show that yet. Update Plutos and try again.";

/// What is said when the assistant can't do show-me.
const NO_SHOW_ME: &str =
    "This version of Plutos can't show you the steps yet. Update Plutos and try again.";

/// Whether the assistant takes `show_me` (it lists the feature); else the
/// words to say. Nothing is started either way.
fn can_show_me(socket: &PathBuf) -> Result<(), String> {
    match send(socket, &Request::Status)? {
        Response::Status(s) if s.features.iter().any(|f| f == FEATURE_SHOW_ME) => Ok(()),
        _ => Err(NO_SHOW_ME.into()),
    }
}

/// An older agentd's "didn't understand" to `pap dump` is a plain line.
fn dump_reply(resp: Response) -> Response {
    match resp {
        Response::Error { message } if message == OLD_AGENTD_WORDS => Response::Error {
            message: NEEDS_UPDATE.into(),
        },
        other => other,
    }
}

/// How many detail lines of an approval are printed before the rest are counted.
const DETAIL_LINES: usize = 8;

/// Prints an approval's detail lines, and says how many it left out, so a
/// person never approves something part of which is hidden.
fn print_details(details: &[String]) {
    for d in details.iter().take(DETAIL_LINES) {
        say!("  {}", strip_control(d, false));
    }
    if details.len() > DETAIL_LINES {
        say!("  ...and {} more", details.len() - DETAIL_LINES);
    }
}

/// Prints what has not been run yet, if anything.
fn print_not_run(not_run: &[String]) {
    if !not_run.is_empty() {
        say!("Not run yet: {}", strip_control(&not_run.join(", "), false));
    }
}

/// Prints a response and returns the exit code: 0 fine, 1 error, 2 refused.
fn show(resp: Response) -> u8 {
    let line = |s: &str| strip_control(s, false);
    let block = |s: &str| strip_control(s, true);
    match resp {
        Response::Done { message, .. } => {
            say!("{}", block(&message));
            0
        }
        Response::NeedsApproval {
            id,
            summary,
            details,
            not_run,
            ..
        } => {
            say!("{}", line(&summary));
            print_details(&details);
            print_not_run(&not_run);
            say!("Approval id: {id}");
            say!("To go ahead, run: pikko approve {id}");
            0
        }
        Response::Refused { message, .. } => {
            say!("{}", block(&message));
            2
        }
        Response::History(items) => {
            if items.is_empty() {
                say!("Nothing has been done yet.");
            }
            for i in items {
                let undo = if i.undoable { " (can be put back)" } else { "" };
                say!("{}: {}{undo}", ago(i.at_unix), line(&i.summary));
            }
            0
        }
        Response::Tiers(items) => {
            for i in items {
                say!("{:<24} {}", line(&i.action), tier_words(i.tier));
            }
            0
        }
        Response::Error { message } => {
            esay!("{}", block(&message));
            1
        }
        Response::Looked { description, .. } => {
            say!("{}", block(&description));
            0
        }
        Response::Pending(items) => {
            if items.is_empty() {
                say!("Nothing is waiting for an answer.");
            }
            for q in items {
                say!("{}", line(&q.summary));
                print_details(&q.details);
                say!("To go ahead, run: pikko approve {}", q.id);
            }
            0
        }
        Response::Session(v) => {
            say!("{}", block(&v.text));
            0
        }
        Response::PapDump { json } => {
            say!("{json}");
            0
        }
        Response::Connectors(v) => {
            if let Some(m) = &v.message {
                say!("{}", block(m));
            }
            if v.device_only {
                say!("\"This device only\" is on, so no connector is used.");
            }
            if v.connectors.is_empty() {
                say!("No connectors yet.");
            }
            for c in &v.connectors {
                let may = if c.changes_allowed {
                    "may read and change things, asking each time"
                } else {
                    "may only read, asking each time"
                };
                say!("{}  {}  {}", line(&c.id), line(&c.name), line(&c.address));
                say!("  {may}");
                if c.changed {
                    say!(
                        "  A tool changed what it does. Run: pikko connectors refresh {}",
                        line(&c.id)
                    );
                }
                for t in &c.tools {
                    let kind = match t.kind {
                        pikko_agent::ipc::ConnectorKind::Read => "reads",
                        pikko_agent::ipc::ConnectorKind::Change => "changes",
                        pikko_agent::ipc::ConnectorKind::Send => "sends",
                        pikko_agent::ipc::ConnectorKind::Delete => "deletes",
                        pikko_agent::ipc::ConnectorKind::Pay => "pays",
                    };
                    let state = if t.usable { "usable" } else { "not usable" };
                    let note = t
                        .note
                        .as_deref()
                        .map(|n| format!(": {}", line(n)))
                        .unwrap_or_default();
                    say!("    {}  {kind}  {state}{note}", line(&t.name));
                }
            }
            0
        }
        // Replies this command never asks for.
        Response::Working { .. }
        | Response::Status(_)
        | Response::CloudUse { .. }
        | Response::DeviceOnly { .. }
        | Response::MadeApps(_)
        | Response::Changed { .. }
        | Response::ApprovalSettled { .. }
        | Response::Jobs(_)
        | Response::ReviewState(_)
        | Response::AllStopped { .. }
        | Response::JobEvent { .. }
        | Response::Progress { .. }
        | Response::Question { .. }
        | Response::QuestionClosed { .. }
        | Response::QuestionPicture { .. }
        | Response::PapGrant { .. }
        | Response::PapAsk { .. }
        | Response::PapReading { .. }
        | Response::Offer(_)
        | Response::Repeats(_)
        | Response::Snapshot { .. }
        | Response::Suggestion { .. }
        | Response::FileResults { .. }
        | Response::ClockRows { .. }
        | Response::Prefs(_)
        | Response::Spend(_)
        | Response::WindowGroups(_) => {
            esay!("I got an answer I wasn't expecting.");
            1
        }
    }
}

/// `pikko look`: the description, then where it was read. 3 when it needs an OK.
fn show_look(resp: Response) -> u8 {
    match resp {
        Response::Looked { description, place } => {
            say!("{}", strip_control(&description, true));
            match place {
                Some(Where::Cloud) => say!("(looked using the cloud)"),
                Some(Where::Device) => say!("(looked on this device)"),
                None => {}
            }
            0
        }
        Response::NeedsApproval {
            id,
            summary,
            details,
            not_run,
            ..
        } => {
            say!("{}", strip_control(&summary, false));
            print_details(&details);
            print_not_run(&not_run);
            say!("Run: pikko approve {id}");
            3
        }
        other => show(other),
    }
}

/// `pikko pending`: `<id>  <summary>`, details indented below.
fn show_pending(resp: Response, ids_only: bool) -> u8 {
    match resp {
        Response::Pending(items) => {
            if items.is_empty() {
                if !ids_only {
                    say!("Nothing is waiting for you.");
                }
                return 0;
            }
            for q in items {
                if ids_only {
                    say!("{}", q.id);
                    continue;
                }
                say!("{}  {}", q.id, strip_control(&q.summary, false));
                print_details(&q.details);
            }
            0
        }
        other => show(other),
    }
}

/// `pikko pending` lists the screen questions and also the approvals the
/// assistant holds (a cleanup, an install), which are a separate request. An
/// older assistant doesn't know it, and then only the first list is shown;
/// any other failure is reported as it is.
fn with_held_approvals(socket: &PathBuf, screen: Response) -> Response {
    let Response::Pending(screen_questions) = screen else {
        return screen;
    };
    let held = match send(socket, &Request::PendingApprovals) {
        Ok(Response::Pending(held)) => held,
        // Only an assistant that doesn't know the request has nothing to add.
        Ok(Response::Error { message }) if message == OLD_AGENTD_WORDS => Vec::new(),
        // Anything else (a refusal, a bad answer, no answer) is said, never
        // turned into "Nothing is waiting" while an approval may be.
        Ok(other) => return other,
        Err(message) => return Response::Error { message },
    };
    let mut all = held;
    for q in screen_questions {
        if !all.iter().any(|h| h.id == q.id) {
            all.push(q);
        }
    }
    Response::Pending(all)
}

/// The screen-access switch is a setting on this computer, not the daemon's.
fn screen_access(state: Option<ScreenState>) -> u8 {
    let access = GsettingsAccess::system();
    match state.unwrap_or(ScreenState::Status) {
        ScreenState::Status => {}
        s => {
            if access.set(matches!(s, ScreenState::On)).is_err() {
                esay!("I couldn't change that setting.");
                return 1;
            }
        }
    }
    say!(
        "Screen access is {}.",
        if access.allowed() { "on" } else { "off" }
    );
    0
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // Completions come from the command line's own shape; the daemon isn't needed.
    if let Cmd::Completions { shell } = cli.command {
        let mut script = Vec::new();
        clap_complete::generate(
            clap_complete::Shell::from(shell),
            &mut Cli::command(),
            "pikko",
            &mut script,
        );
        out::bytes(&script);
        return ExitCode::SUCCESS;
    }
    if let Cmd::ScreenAccess { state } = cli.command {
        return ExitCode::from(screen_access(state));
    }
    // Update settings are local files; the daemon isn't needed.
    if let Cmd::Updates { action } = &cli.command {
        let on = match action {
            None | Some(UpdatesCmd::Status) => None,
            Some(UpdatesCmd::On) => Some(true),
            Some(UpdatesCmd::Off) => Some(false),
            Some(UpdatesCmd::Channel { name }) => {
                return ExitCode::from(updates_cmd::channel(name.as_ref().map(|n| match n {
                    ChannelName::Stable => pikko_agent::updates::Channel::Stable,
                    ChannelName::Testing => pikko_agent::updates::Channel::Testing,
                })));
            }
            Some(UpdatesCmd::Now) => return ExitCode::from(updates_cmd::now()),
        };
        return ExitCode::from(updates_cmd::run(on));
    }
    // Model choices are a local file too.
    if let Cmd::Models { action } = &cli.command {
        return ExitCode::from(match action {
            None => models_cli::show(),
            Some(ModelsCmd::Set { key, id }) => models_cli::set(key, id),
        });
    }
    let socket = match cli.socket.map(Ok).unwrap_or_else(default_socket) {
        Ok(s) => s,
        Err(SocketPathError::NotFound) => {
            esay!("I couldn't find where the assistant listens. Use --socket to tell me.");
            return ExitCode::from(1);
        }
        Err(e) => {
            esay!("{e}");
            return ExitCode::from(1);
        }
    };
    let mut ids_only = false;
    let mut is_look = false;
    let req = match cli.command {
        Cmd::ScreenAccess { .. } => unreachable!("handled above"),
        Cmd::Look { window } => {
            is_look = true;
            Request::Look { window }
        }
        Cmd::Do {
            even_while_sharing,
            show_me,
            goal,
        } => {
            // An assistant from before show-me would read it as an
            // ordinary `do`, and act: it is asked first.
            if show_me && let Err(words) = can_show_me(&socket) {
                esay!("{words}");
                return ExitCode::from(1);
            }
            // The approval is shown the same way as for `look`: exit 3.
            is_look = true;
            Request::Do {
                goal: goal.join(" "),
                allow_while_shared: even_while_sharing,
                show_me,
            }
        }
        Cmd::Pap {
            action: PapCmd::Dump { window },
        } => Request::PapDump { window },
        Cmd::Stop => Request::Stop,
        Cmd::Pending { ids } => {
            ids_only = ids;
            Request::Pending
        }
        Cmd::Ask { text } => Request::Ask {
            text: text.join(" "),
            stream: false,
            accept: vec![],
        },
        Cmd::Approve { id, always: false } => Request::Approve { id },
        Cmd::Approve { id, always: true } => Request::ApproveAlways { id },
        Cmd::Decline { id } => Request::Decline { id },
        Cmd::Undo => Request::Undo { change_id: None },
        Cmd::EmptyStaging => Request::EmptyStaging,
        Cmd::DeviceOnly { state } => Request::SetDeviceOnly {
            on: matches!(state, OnOff::On),
        },
        Cmd::History => Request::History,
        Cmd::Connectors { action } => match action {
            None | Some(ConnectorCmd::List) => Request::ConnectorList,
            Some(ConnectorCmd::Add { address, token }) => {
                let token = if token {
                    let mut t = String::new();
                    if std::io::stdin().read_line(&mut t).is_err() || t.trim().is_empty() {
                        esay!("I didn't get a token on standard input.");
                        return ExitCode::from(1);
                    }
                    Some(pikko_agent::ipc::SecretString::new(t.trim()))
                } else {
                    None
                };
                Request::ConnectorAdd { address, token }
            }
            Some(ConnectorCmd::Remove { id }) => Request::ConnectorRemove { id },
            Some(ConnectorCmd::AllowChanges { id, state }) => Request::ConnectorAllowChanges {
                id,
                on: matches!(state, OnOff::On),
            },
            Some(ConnectorCmd::Refresh { id }) => Request::ConnectorRefresh { id },
        },
        Cmd::Tiers { action: None } => Request::Tiers,
        Cmd::Tiers {
            action: Some(TierCmd::Ok),
        } => Request::ClearSafeMode,
        Cmd::Updates { .. } | Cmd::Models { .. } | Cmd::Completions { .. } => {
            unreachable!("handled above")
        }
        Cmd::Tiers {
            action: Some(TierCmd::Set { action, tier }),
        } => {
            let Some(tier) = parse_tier(&tier.join(" ")) else {
                esay!("Pick one of: just_does_it, asks_first, off.");
                return ExitCode::from(1);
            };
            Request::SetTier { action, tier }
        }
    };
    match send(&socket, &req) {
        Ok(resp) if is_look => ExitCode::from(show_look(resp)),
        Ok(resp) if matches!(req, Request::PapDump { .. }) => {
            ExitCode::from(show(dump_reply(resp)))
        }
        Ok(resp) if matches!(req, Request::Pending) => {
            ExitCode::from(show_pending(with_held_approvals(&socket, resp), ids_only))
        }
        Ok(resp) => ExitCode::from(show(resp)),
        Err(msg) => {
            esay!("{}", strip_control(&msg, true));
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NEEDS_UPDATE, Response, Tier, ago_at, dump_reply, parse_tier, tier_words};

    #[test]
    fn an_older_assistant_is_told_to_update_for_the_dump() {
        let old = Response::Error {
            message: "I didn't understand that request.".into(),
        };
        assert_eq!(
            dump_reply(old),
            Response::Error {
                message: NEEDS_UPDATE.into()
            }
        );
        let other = Response::Error {
            message: "Something else.".into(),
        };
        assert_eq!(dump_reply(other.clone()), other);
    }

    #[test]
    fn settable_tiers_accept_their_displayed_words_and_aliases() {
        for tier in [Tier::JustDoesIt, Tier::AsksFirst, Tier::Off] {
            assert_eq!(parse_tier(tier_words(tier)), Some(tier));
        }
        for (input, tier) in [
            ("Just DOES it", Tier::JustDoesIt),
            ("just_does_it", Tier::JustDoesIt),
            ("just-does-it", Tier::JustDoesIt),
            ("ASKS FIRST", Tier::AsksFirst),
            ("asks_first", Tier::AsksFirst),
            ("asks-first", Tier::AsksFirst),
            ("Off", Tier::Off),
        ] {
            assert_eq!(parse_tier(input), Some(tier), "{input}");
        }
    }

    #[test]
    fn user_only_and_unknown_tiers_are_not_choices() {
        for input in ["user_only", "user-only", tier_words(Tier::UserOnly), "ask"] {
            assert_eq!(parse_tier(input), None, "{input}");
        }
    }

    /// The product is Plutos; only the command is called pikko.
    #[test]
    fn help_and_services_call_the_product_plutos() {
        use clap::CommandFactory;

        fn walk(cmd: &mut clap::Command, path: &str, out: &mut Vec<String>) {
            out.push(format!("{path}:\n{}", cmd.render_long_help()));
            for sub in cmd.get_subcommands_mut() {
                let name = format!("{path} {}", sub.get_name());
                walk(sub, &name, out);
            }
        }

        let mut pages = Vec::new();
        walk(&mut super::Cli::command(), "pikko", &mut pages);
        for page in &pages {
            assert!(!page.contains("Pikko"), "old product name in:\n{page}");
        }
        for unit in [
            "../packaging/pikko-agentd.service",
            "../packaging/pikko-linkd.service",
            "../../os/snapup/data/pikko-snapup.service",
            "../../os/snapup/data/pikko-snapup.timer",
            "../../os/snapup/data/pikko-snapup-restart.service",
            "../../os/snapup/data/pikko-snapup-restart.timer",
        ] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(unit);
            let text = std::fs::read_to_string(&path).unwrap();
            let description = text
                .lines()
                .find(|l| l.starts_with("Description="))
                .unwrap();
            assert!(!description.contains("Pikko"), "{unit}: {description}");
        }
    }

    #[test]
    fn long_help_lists_the_exit_codes() {
        use clap::CommandFactory;
        let help = super::Cli::command().render_long_help().to_string();
        let tail = help
            .split("Exit status:")
            .nth(1)
            .expect("an Exit status list");
        for code in ["0", "1", "2", "3"] {
            assert!(
                tail.lines().any(|l| l.trim_start().starts_with(code)),
                "no line for exit code {code}: {tail}"
            );
        }
    }

    #[test]
    fn history_age_formats_at_unit_boundaries() {
        let now = 1_000_000;
        for (seconds, expected) in [
            (0, "just now"),
            (59, "just now"),
            (60, "1 min ago"),
            (3599, "59 min ago"),
            (3600, "1 h ago"),
            (86_399, "23 h ago"),
            (86_400, "1 day ago"),
            (172_799, "1 day ago"),
            (172_800, "2 days ago"),
        ] {
            assert_eq!(
                ago_at(now - seconds, now),
                expected,
                "age in seconds: {seconds}"
            );
        }
    }

    #[test]
    fn future_history_time_is_just_now() {
        assert_eq!(ago_at(1_000_001, 1_000_000), "just now");
    }

    /// The tab-completion files in `core/packaging/completions` are what
    /// `pikko completions bash|zsh|fish` prints, and the package installs
    /// them. If a command changes, this test rewrites them: commit them.
    #[test]
    fn completions_are_current() {
        use clap::CommandFactory;
        use clap_complete::Shell;
        use std::path::Path;

        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../packaging/completions");
        let files = [
            (Shell::Bash, "pikko.bash"),
            (Shell::Zsh, "_pikko"),
            (Shell::Fish, "pikko.fish"),
        ];
        let mut stale = false;
        for (shell, name) in files {
            let mut want = Vec::new();
            clap_complete::generate(shell, &mut super::Cli::command(), "pikko", &mut want);
            let path = dir.join(name);
            if std::fs::read(&path).ok().as_deref() != Some(&want[..]) {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, &want).unwrap();
                stale = true;
            }
        }
        assert!(
            !stale,
            "{} was out of date and has been rewritten: commit it",
            dir.display()
        );
    }

    /// The man pages in `core/packaging/man` are made from the help text
    /// above, one per command (`man pikko`, `man pikko-ask`, ...), and the
    /// package installs them. If the help text changes, this test rewrites
    /// the pages: commit them.
    #[test]
    fn man_pages_are_current() {
        use clap::CommandFactory;
        use std::collections::BTreeMap;
        use std::path::Path;

        fn pages(dir: &Path) -> BTreeMap<String, Vec<u8>> {
            std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|x| x == "1"))
                .map(|p| {
                    let name = p.file_name().unwrap().to_string_lossy().into_owned();
                    (name, std::fs::read(&p).unwrap())
                })
                .collect()
        }

        let committed = Path::new(env!("CARGO_MANIFEST_DIR")).join("../packaging/man");
        let fresh = tempfile::tempdir().unwrap();
        // Without the version, so a release doesn't change the pages.
        clap_mangen::generate_to(super::Cli::command().version(None), fresh.path()).unwrap();
        let want = pages(fresh.path());
        assert!(want.contains_key("pikko.1"), "{:?}", want.keys());
        if pages(&committed) != want {
            let _ = std::fs::remove_dir_all(&committed);
            std::fs::create_dir_all(&committed).unwrap();
            for (name, page) in &want {
                std::fs::write(committed.join(name), page).unwrap();
            }
            panic!(
                "{} was out of date and has been rewritten: commit it",
                committed.display()
            );
        }
    }
}
