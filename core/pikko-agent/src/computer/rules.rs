//! Which on-screen actions are fine, which need a yes, and which stop for the user.

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use pap_tree::{Action, Mirror, Node, Refs, Risk, Role, States, UndoKind};
use regex::Regex;
use serde::Deserialize;

use super::action::{ComputerAction, Element, Point, Rect, Target};
use super::{command_apps, field_names, private_titles};
use crate::tier::{Policy, Tier};

/// Keys the assistant may press.
pub const ALLOWED_KEYS: &[&str] = &[
    "enter",
    "tab",
    "shift+tab",
    "escape",
    "up",
    "down",
    "left",
    "right",
    "space",
    "backspace",
    "delete",
    "cmd+c",
    "cmd+v",
    "cmd+a",
    "cmd+f",
    "cmd+t",
    "cmd+w",
    "cmd+z",
    "home",
    "end",
    "pageup",
    "pagedown",
];

const RISKY_WORDS: &str = "send|post|publish|buy|pay|order|delete|remove|erase|format|uninstall|confirm|submit|accept|agree|transfer";
const SECRET_NAMES: &str =
    r"password|passcode|\bpin\b|card number|cvv|cvc|one-time code|verification code";
const SIGN_IN_TITLES: &str = r"sign in|log in|two-factor|2fa|captcha|verify you are human";
/// Mac windows that ask for a password or Touch ID, matched inside the owner id.
const AUTH_WINDOW_OWNERS: &[&str] = &["securityagent", "coreautha", "usernotificationcenter"];
/// Pikko's own prompts: always the user's, whatever the window is called.
const PIKKO_PROMPT_OWNERS: &[&str] = &["org.pikkoos.shell.prompt", "org.pikkoos.polkit"];

/// What a refusal says when the model aims at one of Pikko's own surfaces.
/// The input helper refuses with the same words (`PIKKO_OWN` there).
pub const PIKKO_OWN_WORDS: &str = "That belongs to Plutos, so I didn't touch it.";
/// Pikko's own surfaces: approval cards, banners and the computer-control bar.
const PIKKO_SURFACE_OWNERS: &[&str] = &[
    "org.pikkoos.shell",
    "org.pikkoos.shell.banner",
    "org.pikkoos.shell.bar",
];

/// Whole words in an app id that name a program which runs what is typed
/// into it: Pikko Terminal (`org.pikkoos.Terminal`), gnome-terminal, console,
/// ptyxis, kitty, foot, alacritty, konsole, xterm, wezterm, tilix, terminator.
const COMMAND_APP_WORDS: &[&str] = &[
    "terminal",
    "console",
    "ptyxis",
    "kitty",
    "foot",
    "footclient",
    "alacritty",
    "konsole",
    "xterm",
    "uxterm",
    "wezterm",
    "tilix",
    "terminator",
    "rxvt",
    "urxvt",
    "st",
    "krunner",
    "rofi",
    "wofi",
    "dmenu",
    "ulauncher",
    "fuzzel",
];
/// Window titles of "Run a command" boxes.
const RUN_DIALOG_TITLE: &str = r"run (?:a )?(?:command|program|application)|^run$|enter a command";

/// True when `e` is in an app that executes what is typed into it, or in a Run dialog.
fn runs_commands(e: &Element) -> bool {
    let id = e.app_bundle.to_lowercase();
    let id = id.strip_suffix(".desktop").unwrap_or(&id);
    id.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| COMMAND_APP_WORDS.contains(&w))
        || RULES.run_dialog.is_match(&e.window_title)
        || runs_commands_too(e, id)
}

/// The other ways `e` (its app id `id` in small letters) is known to run
/// commands: by its whole app id, by the terminal role (an editor's
/// terminal), or by its desktop entry's `TerminalEmulator` category.
fn runs_commands_too(e: &Element, id: &str) -> bool {
    let own = e.app_bundle.trim();
    let own = own.strip_suffix(".desktop").unwrap_or(own);
    command_apps::named_command_app(id)
        || command_apps::terminal_role(&e.role)
        || command_apps::terminal_by_entry(own)
}

/// [`runs_commands`] for the node at the end of `path` (as `e`), or any
/// node with the terminal role on the way to it.
fn runs_commands_at(e: &Element, path: &[&Node]) -> bool {
    runs_commands(e) || path.iter().any(|n| n.role == Role::Terminal)
}

/// Where `e` is, for a question: its window's title, else its app id.
fn command_place(e: &Element) -> &str {
    if e.window_title.is_empty() {
        e.app_bundle.as_str()
    } else {
        e.window_title.as_str()
    }
}

/// A screen step in a place that runs commands, beyond typing there: a
/// button that goes ahead past a warning shown to the person is theirs to
/// press, and a click or drag there (a terminal's own buttons run commands
/// too, as a launcher's entries do) waits for a yes. Scrolling is free.
fn command_app_step(
    action: &ComputerAction,
    target: Option<&Element>,
    involved: &[&Element],
) -> Option<Verdict> {
    if matches!(action, ComputerAction::Scroll { .. }) {
        return None;
    }
    if involved
        .iter()
        .any(|e| command_apps::persons_button(&e.name) && runs_commands(e))
    {
        return Some(Verdict::HandOver {
            reason: command_apps::PERSONS_BUTTON_WORDS.into(),
        });
    }
    if matches!(
        action,
        ComputerAction::Click { .. } | ComputerAction::Drag { .. }
    ) && let Some(e) = target
        && runs_commands(e)
    {
        let what = if e.name.trim().is_empty() {
            "Click".to_string()
        } else {
            format!("Click \"{}\"", e.name)
        };
        return Some(Verdict::AskFirst {
            preview: format!(
                "{what} in a place that runs commands (\"{}\"). It can run a command.",
                command_place(e)
            ),
        });
    }
    None
}

/// A named action in a place that runs commands: anything but scrolling
/// or moving the focus there waits for a yes, as typing there does (or is
/// refused or the person's, when its tier says so).
fn command_app_question(plan: &PapPlan, m: &Mirror, policy: &Policy) -> Option<Verdict> {
    if only_scrolls(&plan.verb) || plan.verb == "focus" {
        return None;
    }
    let path = path_to(m, plan.node?);
    let e = as_element(&path)?;
    if !runs_commands_at(&e, &path) {
        return None;
    }
    Some(match policy.tier_for(screen_tier(plan.risk)) {
        Tier::Off => reject(SWITCHED_OFF),
        Tier::UserOnly => Verdict::HandOver {
            reason: ONLY_YOU.into(),
        },
        Tier::JustDoesIt | Tier::AsksFirst => Verdict::AskFirst {
            preview: format!(
                "{} in a place that runs commands (\"{}\"). It can run a command.",
                plan.preview,
                command_place(&e)
            ),
        },
    })
}

fn is_pikko_surface(e: &Element) -> bool {
    PIKKO_SURFACE_OWNERS
        .iter()
        .any(|o| e.app_bundle.eq_ignore_ascii_case(o))
}

/// True when `owner` is a system window that asks the user to prove who they are.
pub fn is_system_prompt_owner(owner: &str) -> bool {
    let o = owner.to_lowercase();
    AUTH_WINDOW_OWNERS.iter().any(|w| o.contains(w)) || PIKKO_PROMPT_OWNERS.iter().any(|w| o == *w)
}

static REGEX_BUILDS: AtomicUsize = AtomicUsize::new(0);

/// The fixed patterns, built once on first use.
struct RuleRegexes {
    risky: Regex,
    secret: Regex,
    sign_in: Regex,
    run_dialog: Regex,
}

static RULES: LazyLock<RuleRegexes> = LazyLock::new(|| {
    REGEX_BUILDS.fetch_add(1, Ordering::SeqCst);
    RuleRegexes {
        risky: word_regex(RISKY_WORDS),
        secret: Regex::new(&format!("(?i){SECRET_NAMES}")).expect("fixed pattern"),
        sign_in: word_regex(SIGN_IN_TITLES),
        run_dialog: Regex::new(&format!("(?i){RUN_DIALOG_TITLE}")).expect("fixed pattern"),
    }
});

/// How many times the rule patterns were built (1 once any rule has run).
pub fn rule_regex_builds() -> usize {
    REGEX_BUILDS.load(Ordering::SeqCst)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Allow,
    AskFirst { preview: String },
    HandOver { reason: String },
    Reject { reason: String },
}

/// Apps and windows the assistant never sees and never targets.
#[derive(Debug, Clone, PartialEq)]
pub struct NeverShow {
    pub bundle_ids: Vec<String>,
    /// Display names of the same apps, so opening them by name is refused too.
    pub app_names: Vec<String>,
    /// A window whose title contains any of these (any capitals) is hidden,
    /// and so is a private browser window in any language (`private_titles`).
    pub title_words: Vec<String>,
    /// Sites never read (Task 44a), as `pap_tree::Site` writes them: the
    /// file's `sites` (exact). The built-in password managers' pages, and
    /// every site under them, are always added (`hides_site`). Their pages
    /// are closed whole and can't be granted anything.
    pub sites: Vec<String>,
}

impl Default for NeverShow {
    fn default() -> Self {
        Self {
            bundle_ids: [
                "com.1password.1password",
                "com.bitwarden.desktop",
                "org.keepassxc.KeePassXC",
                "com.apple.keychainaccess",
                "com.apple.Passwords",
                "org.gnome.seahorse.Application",
                "org.gnome.World.Secrets",
                "org.pikkoos.shell.bar",
                // Plutos Browser's private windows and its saved-password
                // fill window: one process, so their own app ids (Tasks 45e and 45i).
                "org.pikkoos.Browser.Private",
                "org.pikkoos.Browser.Fill",
                // The ids these apps' Linux packages use (their desktop
                // files and app ids), beside the names below.
                "com.onepassword.OnePassword",
                "org.gnome.Seahorse",
                "org.kde.kwalletmanager",
                "org.kde.kwalletmanager5",
                "keepass",
                "KeePass2",
                // Other password managers and code apps, as Flathub names them.
                "me.proton.Pass",
                "io.enpass.Enpass",
                "com.nordpass.NordPass",
                "com.artemchep.keyguard",
                "com.onekeepass.OneKeePass",
                "com.rabbit_company.passky",
                "org.pwsafe.pwsafe",
                "app.drey.KeyRack",
                "me.proton.Authenticator",
                "com.belmoussaoui.Authenticator",
                "io.ente.auth",
                "com.yubico.yubioath",
                "com.github.paolostivanin.OTPClient",
                "org.kde.keysmith",
            ]
            .map(String::from)
            .to_vec(),
            app_names: [
                "1Password",
                "Bitwarden",
                "KeePassXC",
                "Keychain Access",
                "Passwords",
                "Passwords and Keys",
                "Secrets",
                "KeePass Password Safe",
                "KWalletManager",
                "Proton Pass",
                "Enpass",
                "NordPass",
                "Keeper Password Manager",
                "Dashlane",
                "LastPass",
                "Keyguard",
                "OneKeePass",
                "Passky",
                "Password Safe",
                "Key Rack",
                "Authenticator",
                "Proton Authenticator",
                "Ente Auth",
                "Yubico Authenticator",
                "Authy",
                "OTPClient",
                "Keysmith",
            ]
            .map(String::from)
            .to_vec(),
            title_words: vec!["Private".into(), "Incognito".into()],
            // The person's own; the built-in ones are `pap_tree`'s.
            sites: Vec::new(),
        }
    }
}

impl NeverShow {
    /// Reads the editable file (`~/.config/pikko/never-show.toml`). Entries are added
    /// to the built-in list, which always stays.
    pub fn from_toml(text: &str) -> Result<Self, String> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Raw {
            bundle_ids: Vec<String>,
            app_names: Vec<String>,
            title_words: Vec<String>,
            sites: Vec<String>,
        }
        fn merge(base: &mut Vec<String>, extra: Vec<String>) {
            for x in extra {
                if !base.iter().any(|b| b.eq_ignore_ascii_case(&x)) {
                    base.push(x);
                }
            }
        }
        let raw: Raw = toml::from_str(text)
            .map_err(|_| "The never-show list isn't written correctly.".to_string())?;
        let mut me = Self::default();
        merge(&mut me.bundle_ids, raw.bundle_ids);
        merge(&mut me.app_names, raw.app_names);
        merge(&mut me.title_words, raw.title_words);
        // A site as the person wrote it (an address will do); one that
        // isn't a site can't be read anyway.
        let sites: Vec<String> = raw
            .sites
            .iter()
            .filter_map(|s| pap_tree::Site::from_url(s.trim()))
            .map(|s| s.as_str().to_string())
            .collect();
        merge(&mut me.sites, sites);
        Ok(me)
    }

    /// Whether `site` (as `pap_tree::Site` writes it) is never read.
    pub fn hides_site(&self, site: &str) -> bool {
        pap_tree::never_shown_builtin(site) || self.sites.iter().any(|s| s == site)
    }

    pub fn hides_app_name(&self, name: &str) -> bool {
        let n = name.trim().trim_end_matches(".app").trim();
        let lower = n.to_lowercase();
        // A name, or a name then a space and more ("1Password 7").
        let by_name = self.app_names.iter().any(|a| {
            let a = a.to_lowercase();
            lower == a
                || lower
                    .strip_prefix(&a)
                    .is_some_and(|rest| rest.starts_with(' '))
        });
        // A desktop id ("org.keepassxc.KeePassXC.desktop") or a bundle id.
        let id = lower.strip_suffix(".desktop").unwrap_or(&lower);
        by_name || self.bundle_ids.iter().any(|b| b.eq_ignore_ascii_case(id))
    }

    /// Whether the app with id `app_id` (a window's app id, its unit's
    /// app or a `.desktop` id) is on the list: by id, or by name, as
    /// [`NeverShow::hides_app_name`] matches ("bitwarden", "1Password").
    pub fn hides_app_id(&self, app_id: &str) -> bool {
        let id = app_id.trim();
        let id = id.strip_suffix(".desktop").unwrap_or(id);
        !id.is_empty() && self.hides_app_name(id)
    }

    pub fn hides(&self, e: &Element) -> bool {
        let title = e.window_title.to_lowercase();
        self.hides_app_id(&e.app_bundle)
            || self
                .title_words
                .iter()
                .any(|w| !w.is_empty() && title.contains(&w.to_lowercase()))
            || private_titles::is_private(&e.window_title)
    }
}

/// Whether a button called `name` waits for a yes: a risky word in English,
/// or in another language (the words named actions are judged by too). An
/// invisible character inside a word never hides it (`pap_tree::readings`).
fn risky(name: &str) -> bool {
    english_risky(name) || pap_tree::risk_in_other_languages(name) > Risk::Read
}

/// Whether Enter in a window titled `title` waits for a yes: a risky word in
/// English, or in a language with spaces (a title isn't a button's label).
fn risky_title(title: &str) -> bool {
    english_risky(title) || pap_tree::risk_in_spaced_languages(title) > Risk::Read
}

/// A risky English word in any reading of `text` ("Con\u{ad}firm").
fn english_risky(text: &str) -> bool {
    pap_tree::readings(text)
        .iter()
        .any(|t| RULES.risky.is_match(t))
}

fn word_regex(words: &str) -> Regex {
    Regex::new(&format!(r"(?i)\b(?:{words})\b")).expect("fixed pattern")
}

/// Why a field for a code or a card detail is the person's.
const CODE_OR_CARD: &str = "This asks for a secret code or card detail.";

/// A field whose app-given key (`card_number`, `otp`) names a code or a
/// card detail is the person's too, whatever its name's language.
fn key_stop(n: &Node) -> Option<String> {
    (takes_text(n)
        && n.key
            .as_deref()
            .is_some_and(field_names::key_names_code_or_card))
    .then(|| format!("This needs you: {CODE_OR_CARD}"))
}

fn hard_stop(e: &Element) -> Option<String> {
    let owner = e.app_bundle.to_lowercase();
    let title = e.window_title.to_lowercase();
    // The prompt is asked first: the shell lists it as a must-hide (secure)
    // element too, and "prove it's you" is the better words for it.
    let why = if PIKKO_PROMPT_OWNERS.iter().any(|o| owner == *o)
        || (is_system_prompt_owner(&owner) && title.contains("authenticat"))
    {
        "Your computer is asking you to prove it's you."
    } else if e.role == "AXSecureTextField" || e.secure || field_names::password_role(&e.role) {
        "This is a password box."
    } else if RULES.secret.is_match(&e.name)
        || (field_names::field_role(&e.role) && field_names::names_code_or_card(&e.name))
    {
        CODE_OR_CARD
    } else if RULES.sign_in.is_match(&e.window_title) || field_names::sign_in_title(&e.window_title)
    {
        "This page is asking you to sign in or prove you're human."
    } else {
        return None;
    };
    Some(format!("This needs you: {why}"))
}

fn on_screen(p: Point, screens: &[Rect]) -> bool {
    screens.iter().any(|s| s.contains(p))
}

fn reject(reason: &str) -> Verdict {
    Verdict::Reject {
        reason: reason.into(),
    }
}

/// Judges one action of today's screenshot loop: clicks and typing in a
/// Settings window are judged as anywhere else, as before PAP.
pub fn judge(
    action: &ComputerAction,
    target: Option<&Element>,
    focused: Option<&Element>,
    screens: &[Rect],
    never_show: &NeverShow,
) -> Verdict {
    judge_in(action, target, focused, screens, never_show, false)
}

/// [`judge`] for the text loop, where Settings is look-only: no click, drag
/// or typing lands in a Settings window.
pub fn judge_text(
    action: &ComputerAction,
    target: Option<&Element>,
    focused: Option<&Element>,
    screens: &[Rect],
    never_show: &NeverShow,
) -> Verdict {
    judge_in(action, target, focused, screens, never_show, true)
}

fn judge_in(
    action: &ComputerAction,
    target: Option<&Element>,
    focused: Option<&Element>,
    screens: &[Rect],
    never_show: &NeverShow,
    text_loop: bool,
) -> Verdict {
    // Points off every screen are refused, never moved onto one.
    let points: Vec<Point> = match action {
        ComputerAction::Click {
            target: Target::Point(p),
            ..
        } => vec![*p],
        ComputerAction::Drag { from, to } => vec![*from, *to],
        _ => vec![],
    };
    if points.iter().any(|p| !on_screen(*p, screens)) {
        return reject("That spot isn't on any screen.");
    }

    match action {
        ComputerAction::Press { combo }
            if !ALLOWED_KEYS.contains(&combo.trim().to_lowercase().as_str()) =>
        {
            return reject("I can't press that key.");
        }
        ComputerAction::Click {
            target: Target::Element(_),
            ..
        } if target.is_none() => {
            return reject("I can't find that on screen.");
        }
        ComputerAction::Click {
            target: Target::Element(_),
            ..
        } if target.is_some_and(|t| !t.enabled) => {
            return reject("That isn't available to click right now.");
        }
        ComputerAction::OpenApp { name } if never_show.hides_app_name(name) => {
            return reject("I'm not allowed to use that app or window.");
        }
        _ => {}
    }

    let acts = matches!(
        action,
        ComputerAction::Click { .. }
            | ComputerAction::Drag { .. }
            | ComputerAction::Scroll { .. }
            | ComputerAction::Type { .. }
            | ComputerAction::Press { .. }
    );
    if !acts {
        return Verdict::Allow;
    }
    let types = matches!(
        action,
        ComputerAction::Type { .. } | ComputerAction::Press { .. }
    );
    let involved: Vec<&Element> = target
        .into_iter()
        .chain(types.then_some(focused).flatten())
        .collect();

    // Pikko's own cards, banners and bar are never clicked or typed into: the
    // person is told, because a model reaching for them is not behaving.
    if involved.iter().any(|e| is_pikko_surface(e)) {
        return Verdict::HandOver {
            reason: PIKKO_OWN_WORDS.into(),
        };
    }
    if involved.iter().any(|e| never_show.hides(e)) {
        return reject("I'm not allowed to use that app or window.");
    }
    // In the text loop no click, drag or typing lands in Plutos's Settings
    // window. In any loop none lands on what Plutos may see and use
    // (Task 25): only the person changes the apps' rights.
    if !matches!(action, ComputerAction::Scroll { .. }) {
        if involved.iter().any(|e| in_rights_section(e)) {
            return reject(RIGHTS_WORDS);
        }
        if text_loop && involved.iter().any(|e| e.app_bundle == SETTINGS_APP) {
            return reject(SETTINGS_WORDS);
        }
    }
    if let Some(reason) = involved.iter().find_map(|e| hard_stop(e)) {
        return Verdict::HandOver { reason };
    }
    if let Some(v) = command_app_step(action, target, &involved) {
        return v;
    }
    // Typing or pressing a key into a terminal or Run box is running a
    // command. Every such step waits for the person's yes.
    if types && let Some(e) = involved.iter().find(|e| runs_commands(e)) {
        let what = match action {
            ComputerAction::Type { .. } => "Type into".to_string(),
            ComputerAction::Press { combo } => format!("Press {}", combo.trim().to_lowercase()),
            _ => String::new(),
        };
        let place = if e.window_title.is_empty() {
            e.app_bundle.as_str()
        } else {
            e.window_title.as_str()
        };
        return Verdict::AskFirst {
            preview: format!(
                "{what} a place that runs commands (\"{place}\"). Anything typed there can run."
            ),
        };
    }
    if matches!(
        action,
        ComputerAction::Click { .. } | ComputerAction::Drag { .. }
    ) && let Some(e) = target
        && risky(&e.name)
    {
        return Verdict::AskFirst {
            preview: format!("Click \"{}\"", e.name),
        };
    }
    // Enter or space on a focused button is the same as clicking it.
    if let ComputerAction::Press { combo } = action
        && let combo = combo.trim().to_lowercase()
        && (combo == "enter" || combo == "space")
        && let Some(f) = focused
        && (risky(&f.name) || (combo == "enter" && risky_title(&f.window_title)))
    {
        return Verdict::AskFirst {
            preview: format!("Press {combo} on \"{}\"", f.name),
        };
    }
    if let ComputerAction::Click {
        target: Target::Point(p),
        ..
    } = action
        && target.is_none()
    {
        return Verdict::AskFirst {
            preview: format!(
                "I can't tell what is under the pointer at ({:.0}, {:.0}).",
                p.x, p.y
            ),
        };
    }
    Verdict::Allow
}

// ---- named actions (Task 17) -------------------------------------------------

/// Plutos's own Settings app: in the text loop no click or typing lands in
/// its window (a hard rule by app id); its named actions are the app's to
/// allow. Today's screenshot loop uses it as any other window.
pub const SETTINGS_APP: &str = "org.pikkoos.Settings";
/// What a refusal says for a click or typing in a Settings window.
pub const SETTINGS_WORDS: &str = "Settings is yours to change, so I didn't touch it.";

/// The switches of Settings' "Apps Plutos can see and use" (Task 25), by
/// their names (each switch's label toggles it too, and has its name).
pub const RIGHTS_SWITCHES: [&str; 5] = ["See", "Read text", "Use", "Pixels", "Teach"];
/// The section's heading (its area runs from it to its last switch).
pub const RIGHTS_SECTION: &str = "Apps Plutos can see and use";
/// Why nothing lands there, in any loop.
pub const RIGHTS_WORDS: &str =
    "Only you can change what Plutos may see and use, so I didn't touch it.";

/// Whether `e` is one of the switches (or their labels) of Settings'
/// "Apps Plutos can see and use": never clicked, dragged or typed into by
/// the assistant, whatever the loop. No other part of Settings is named so.
pub fn in_rights_section(e: &Element) -> bool {
    e.app_bundle == SETTINGS_APP && RIGHTS_SWITCHES.contains(&e.name.trim())
}
/// What a refusal says for anything but scrolling in a see-only part.
pub const SEE_ONLY_WORDS: &str = "I can only look at that, so I didn't touch it.";
/// An app the person lets Plutos read but not use (its `act` right is off).
pub const NO_ACT_WORDS: &str = "You haven't let me use that app, so I didn't touch it.";
/// A browser's page whose site the person hasn't let Plutos use (Task
/// 44a), or one it can't tell the site of.
pub const NO_ACT_SITE_WORDS: &str = "You haven't let me use that site, so I didn't touch it.";
/// A window whose app gives itself another app id than its unit's (Task 24).
pub const UNPROVEN_WORDS: &str =
    "I can't tell which app that window belongs to, so I didn't touch it.";
/// What a named action no node or window offers says.
pub const CANT_DO_THAT: &str = "I can't do that on screen.";
const NOT_ON_SCREEN: &str = "I can't find that on screen.";
const NOT_ALLOWED: &str = "I'm not allowed to use that app or window.";
const NOT_NOW: &str = "That isn't available right now.";
const MORE_THAN_ONE: &str = "More than one window can do that, so I didn't guess which.";
const BAD_PARAMS: &str = "The action's details aren't written correctly.";
const SWITCHED_OFF: &str = "That's switched off in your settings.";
const ONLY_YOU: &str = "This needs you: only you can do this.";
/// Added to a question about something that can't be taken back.
pub const CANT_UNDO: &str = "This can't be undone.";

/// The standard verbs, in index order (1-9): every node's own.
pub const STANDARD_VERBS: [&str; 9] = [
    "press",
    "focus",
    "set_value",
    "select",
    "expand",
    "collapse",
    "scroll_into_view",
    "scroll_by",
    "context_menu",
];

/// The index of standard verb `name` (1-9).
pub fn standard_verb(name: &str) -> Option<u32> {
    STANDARD_VERBS
        .iter()
        .position(|v| *v == name)
        .map(|i| i as u32 + 1)
}

/// Verbs that change nothing on screen: the only ones a see-only part takes.
pub fn only_scrolls(verb: &str) -> bool {
    matches!(verb, "scroll_into_view" | "scroll_by")
}

/// Plutos's own reading of an action's risk from its words; the helper
/// checks with the same function just before it asks the app.
pub use pap_tree::{node_risk, plutos_risk, risk_name, site_of};

/// The tier name for actions of risk `r` (`screen.read` … `screen.spend`).
pub fn screen_tier(r: Risk) -> &'static str {
    match r {
        Risk::Read => "screen.read",
        Risk::Change => "screen.change",
        Risk::Send => "screen.send",
        Risk::Delete => "screen.delete",
        Risk::Spend => "screen.spend",
    }
}

/// The nodes from the root to `id`, root first; empty when `id` isn't in
/// the tree (or isn't under the root).
pub fn path_to(m: &Mirror, id: u64) -> Vec<&Node> {
    let mut parent: HashMap<u64, u64> = HashMap::with_capacity(m.len());
    for n in m.iter() {
        for c in &n.children {
            parent.insert(*c, n.id);
        }
    }
    let mut path = Vec::new();
    let mut at = Some(id);
    while let Some(i) = at {
        let Some(n) = m.node(i) else {
            return Vec::new();
        };
        if path.len() > m.len() {
            return Vec::new(); // a cycle: no path
        }
        path.push(n);
        at = parent.get(&i).copied();
    }
    if path.last().map(|n| n.id) != Some(m.root_id()) {
        return Vec::new();
    }
    path.reverse();
    path
}

/// The deepest node at `p` (screen points): the front window there first
/// (the root's children are front to back), then inside it the last child
/// that holds the point (drawn on top). Its path, root first; empty when
/// no window is there.
pub fn path_at(m: &Mirror, p: Point) -> Vec<&Node> {
    let holds = |n: &Node| {
        n.bounds.is_some_and(|b| {
            p.x >= f64::from(b.x)
                && p.x < f64::from(b.x) + f64::from(b.w)
                && p.y >= f64::from(b.y)
                && p.y < f64::from(b.y) + f64::from(b.h)
        })
    };
    let Some(root) = m.root() else {
        return Vec::new();
    };
    let Some(top) = root
        .children
        .iter()
        .filter_map(|c| m.node(*c))
        .find(|n| holds(n))
    else {
        return Vec::new();
    };
    let mut path = vec![root, top];
    let mut at = top;
    while path.len() <= m.len() {
        let Some(next) = at
            .children
            .iter()
            .filter_map(|c| m.node(*c))
            .filter(|n| !n.states.contains(States::OFFSCREEN))
            .rfind(|n| holds(n))
        else {
            break;
        };
        path.push(next);
        at = next;
    }
    path
}

/// The app id of the window on `path` (from its `window.<app id>` key).
/// The app id of the window on `path` (its `window.<app id>` key).
pub fn window_app<'a>(path: &[&'a Node]) -> Option<&'a str> {
    path.iter()
        .filter(|n| n.role == Role::Window)
        .find_map(|n| n.key.as_deref()?.strip_prefix("window."))
}

/// The key (`tab.<n>`) of the tab `path` goes through: a `Tab` node right
/// under its window, as the app host hangs each Office editor's page.
pub fn tab_key<'a>(path: &[&'a Node]) -> Option<&'a str> {
    path.get(2)
        .filter(|n| n.role == Role::Tab)?
        .key
        .as_deref()
        .filter(|k| k.starts_with("tab."))
}

/// The verb that takes back what `namespace`'s verbs did (F23).
pub fn undo_verb(namespace: &str) -> String {
    format!("{namespace}.undo")
}

/// The namespace of app verb `verb` (`sheet` of `sheet.insert_row`).
pub fn namespace(verb: &str) -> &str {
    verb.split('.').next().unwrap_or_default()
}

/// True when a token from `verb`, done at the end of `path`, has somewhere to
/// go back to: an app's window, and its `<namespace>.undo` there.
fn takes_back(m: &Mirror, path: &[&Node], verb: &str) -> bool {
    let undo = undo_verb(namespace(verb));
    window_app(path).is_some()
        && path
            .iter()
            .flat_map(|n| &n.actions)
            .filter_map(|i| m.action(*i))
            .any(|a| a.id == undo)
}

fn window_title<'a>(path: &[&'a Node]) -> &'a str {
    path.iter()
        .find(|n| n.role == Role::Window)
        .map_or("", |n| n.name.as_str())
}

/// Why no input may land at the end of `path`: one of the shell's own
/// surfaces (they are see-only, and the home under the windows may be
/// covered), a Settings window, or a see-only part.
pub fn input_refused(path: &[&Node]) -> Option<&'static str> {
    if shell_surface(path) {
        return Some(PIKKO_OWN_WORDS);
    }
    if window_app(path) == Some(SETTINGS_APP) {
        return Some(SETTINGS_WORDS);
    }
    path.iter()
        .any(|n| n.states.contains(States::SEE_ONLY))
        .then_some(SEE_ONLY_WORDS)
}

/// One of the shell's surfaces (the dock, the menu bar, the app grid, the
/// home): a node right under the root keyed `shell.<name>`.
fn shell_surface(path: &[&Node]) -> bool {
    path.get(1)
        .is_some_and(|n| n.key.as_deref().is_some_and(|k| k.starts_with("shell.")))
}

/// The end of a point question's preview: the point isn't on a canvas.
pub const OFF_CANVAS: &str = "outside a drawing area.";

/// True when `path` (from `path_at`) ends inside a canvas node that nothing
/// above hides: the one place a point target is for (Task 34).
pub fn on_canvas(path: &[&Node]) -> bool {
    path.iter().any(|n| n.role == Role::Canvas)
        && !path
            .iter()
            .any(|n| n.is_secure() || n.states.intersects(States::SECURE | States::HIDDEN))
}

/// The innermost canvas node on `path`, by id.
fn canvas_of(path: &[&Node]) -> Option<u64> {
    path.iter()
        .rev()
        .find(|n| n.role == Role::Canvas)
        .map(|n| n.id)
}

/// A Plutos surface the shell protects: a pane right under the root that
/// isn't a shell surface (`shell.<name>`).
fn protected(path: &[&Node]) -> bool {
    path.get(1).is_some_and(|n| {
        n.role == Role::Pane && !n.key.as_deref().is_some_and(|k| k.starts_with("shell."))
    })
}

/// A node as today's rules see an element, so the hard stops (password
/// boxes, secret codes, sign-in pages, system prompts) are the same ones.
fn as_element(path: &[&Node]) -> Option<Element> {
    let n = path.last()?;
    Some(Element {
        id: super::action::ElementId(format!("#{}", n.id)),
        role: if n.is_secure() {
            "AXSecureTextField".into()
        } else {
            pap_tree::role_name(n.role, n.role_raw.as_deref()).into()
        },
        name: n.name.clone(),
        frame: Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        },
        secure: n.is_secure(),
        enabled: n.states.contains(States::ENABLED),
        app_bundle: window_app(path).unwrap_or_default().to_string(),
        window_title: window_title(path).to_string(),
        default_button: false,
        default_button_unknown: false,
    })
}

/// A named action, resolved against the tree the model saw.
#[derive(Debug, Clone, PartialEq)]
pub struct PapPlan {
    /// The node the helper gets (a window for an app verb).
    pub node: Option<u64>,
    /// A standard verb or an app verb's id.
    pub verb: String,
    pub params: serde_json::Value,
    /// The higher of the app's risk and Plutos's own.
    pub risk: Risk,
    /// The question, if it asks.
    pub preview: String,
    /// What the log says once it is done.
    pub done: String,
    /// How it is undone: as the app's descriptor says, but `Files` where it
    /// says `App` and nothing there offers `<namespace>.undo`. `None` for a
    /// standard verb, which has no descriptor (F3).
    pub undo: Option<UndoKind>,
    /// The app's own words for it, for the history: the descriptor's
    /// label, or what the log says for a standard verb.
    pub label: String,
    /// The window it is in (its node id), and that window's key
    /// (`window.<app id>`) when it has one.
    pub window: Option<(u64, Option<String>)>,
    /// The key of the tab it is in (`tab.<n>`), in a window of tabs.
    pub tab: Option<String>,
    /// The file tokens among its params, in order.
    pub file_tokens: Vec<String>,
    /// Its question says "This can't be undone.": it is never put back.
    pub cant_undo: bool,
    /// The site of the page it is on (Task 44f), as `pap_tree::Site`
    /// writes it; None outside a browser's page.
    pub site: Option<String>,
}

impl PapPlan {
    /// The app id from the window's key (`window.<app id>`).
    pub fn app(&self) -> Option<&str> {
        self.window
            .as_ref()
            .and_then(|(_, k)| k.as_deref())
            .and_then(|k| k.strip_prefix("window."))
            .filter(|a| !a.is_empty())
    }

    /// True when a descriptor says it has no undo at change or higher: the
    /// tier then rises to asks first (Task 17a). A standard verb has no
    /// descriptor and is never raised (F3).
    pub fn raises_for_no_undo(&self) -> bool {
        self.risk >= Risk::Change && self.undo == Some(UndoKind::None)
    }
}

/// What a question adds when a change keeps only part of its undo.
pub const LIMITED_UNDO: &str = "I can only partly undo this:";

/// What `verb` on a node named `what` says in a question.
fn standard_preview(verb: &str, what: &str, params: &serde_json::Value) -> String {
    match verb {
        "press" => format!("Press {what}"),
        "focus" => format!("Go to {what}"),
        "set_value" => match params.get("value") {
            Some(serde_json::Value::String(v)) => {
                format!("Set {what} to \"{}\"", cap_words(v, 60))
            }
            Some(v) => format!("Set {what} to {v}"),
            None => format!("Change {what}"),
        },
        "select" => format!("Select {what}"),
        "expand" => format!("Open {what}"),
        "collapse" => format!("Close {what}"),
        "scroll_into_view" => format!("Scroll to {what}"),
        "scroll_by" => format!("Scroll {what}"),
        _ => format!("Open the menu of {what}"),
    }
}

/// What the log says once `verb` was done on a node named `what` (never a
/// value typed in).
fn standard_done(verb: &str, what: &str) -> String {
    match verb {
        "press" => format!("Pressed {what}"),
        "focus" => format!("Went to {what}"),
        "set_value" => format!("Filled in {what}"),
        "select" => format!("Selected {what}"),
        "expand" => format!("Opened {what}"),
        "collapse" => format!("Closed {what}"),
        "scroll_into_view" => format!("Scrolled to {what}"),
        "scroll_by" => format!("Scrolled {what}"),
        _ => format!("Opened the menu of {what}"),
    }
}

/// Screen text for a question or the log: one line, at most `max` characters.
fn cap_words(s: &str, max: usize) -> String {
    let line: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max - 1).collect();
    format!("{cut}…")
}

/// `"name"`, or the node's ref when it has no name.
fn quoted(n: &Node, refs: &Refs) -> String {
    if n.name.trim().is_empty() {
        refs.name(n.id)
    } else {
        format!("\"{}\"", cap_words(&n.name, 60))
    }
}

/// Resolves a named action (`Act` or `Verb`) against the tree the model
/// saw, and checks everything but the tier. `Err` is the verdict when it
/// can't go ahead at all.
pub fn plan_pap(
    action: &ComputerAction,
    m: &Mirror,
    refs: &Refs,
    never_show: &NeverShow,
) -> Result<PapPlan, Verdict> {
    let (node_ref, verb, params, on_node) = match action {
        ComputerAction::Act {
            node,
            action,
            params,
            ..
        } => (Some(node.as_str()), action.as_str(), params, true),
        ComputerAction::Verb {
            window,
            verb,
            params,
            ..
        } => (window.as_deref(), verb.as_str(), params, false),
        _ => return Err(reject(CANT_DO_THAT)),
    };
    let params = match params {
        serde_json::Value::Null => serde_json::json!({}),
        serde_json::Value::Object(_) => params.clone(),
        _ => return Err(reject(BAD_PARAMS)),
    };
    let named = match node_ref {
        Some(r) => Some(refs.resolve(r).ok_or_else(|| reject(NOT_ON_SCREEN))?),
        None => None,
    };
    // Nothing but scrolling in a see-only part, whatever it offers.
    if let Some(id) = named
        && !only_scrolls(verb)
        && path_to(m, id)
            .iter()
            .any(|n| n.states.contains(States::SEE_ONLY))
    {
        return Err(reject(SEE_ONLY_WORDS));
    }
    // The descriptor, and the node the helper gets.
    let (node, desc) = match (standard_verb(verb), named) {
        (Some(index), Some(id)) if on_node => {
            let n = m.node(id).ok_or_else(|| reject(NOT_ON_SCREEN))?;
            if !n.actions.contains(&index) {
                // On a web page, a risky press Plutos can't do by name is
                // never just refused: it goes to the person, naming the
                // site (a refusal never stands in for a question).
                let path = path_to(m, id);
                if verb == "press"
                    && let Some(site) = site_of(&path)
                    && node_risk("press", "", &path) >= Risk::Send
                {
                    return Err(Verdict::HandOver {
                        reason: site_hand_over_words(site),
                    });
                }
                return Err(reject(CANT_DO_THAT));
            }
            (id, None)
        }
        // A standard verb needs a node; `Verb` is for app verbs.
        (Some(_), _) => return Err(reject(CANT_DO_THAT)),
        (None, Some(id)) => {
            let n = m.node(id).ok_or_else(|| reject(NOT_ON_SCREEN))?;
            let d = n
                .actions
                .iter()
                .filter_map(|i| m.action(*i))
                .find(|a| a.id == verb)
                .ok_or_else(|| reject(CANT_DO_THAT))?;
            (id, Some(d))
        }
        (None, None) => {
            let found: Vec<&Action> = m.actions().iter().filter(|a| a.id == verb).collect();
            let d = match found.as_slice() {
                [] => return Err(reject(CANT_DO_THAT)),
                [d] => *d,
                _ => return Err(reject(MORE_THAN_ONE)),
            };
            let holder = m
                .iter()
                .find(|n| n.actions.contains(&d.index))
                .ok_or_else(|| reject(CANT_DO_THAT))?;
            (holder.id, Some(d))
        }
    };
    let path = path_to(m, node);
    let Some(n) = path.last().copied() else {
        return Err(reject(NOT_ON_SCREEN));
    };
    if node == m.root_id() {
        return Err(reject(CANT_DO_THAT));
    }
    if path.iter().any(|n| n.states.contains(States::HIDDEN)) {
        // A send on a page under a hidden part (a closed form, ADR-0044)
        // is still a send: it goes to the person, naming the site, never
        // a plain refusal.
        if verb == "press"
            && let Some(site) = site_of(&path)
            && node_risk("press", "", &path) >= Risk::Send
        {
            return Err(Verdict::HandOver {
                reason: site_hand_over_words(site),
            });
        }
        return Err(reject(NOT_ALLOWED));
    }
    if protected(&path) {
        return Err(Verdict::HandOver {
            reason: PIKKO_OWN_WORDS.into(),
        });
    }
    if let Some(e) = as_element(&path) {
        if never_show.hides(&e) {
            return Err(reject(NOT_ALLOWED));
        }
        if is_pikko_surface(&e) {
            return Err(Verdict::HandOver {
                reason: PIKKO_OWN_WORDS.into(),
            });
        }
        if let Some(reason) = hard_stop(&e).or_else(|| key_stop(n)) {
            return Err(Verdict::HandOver { reason });
        }
        if !only_scrolls(verb)
            && verb != "focus"
            && command_apps::persons_button(&n.name)
            && runs_commands_at(&e, &path)
        {
            return Err(Verdict::HandOver {
                reason: command_apps::PERSONS_BUTTON_WORDS.into(),
            });
        }
    }
    if !only_scrolls(verb) && path.iter().any(|n| n.states.contains(States::SEE_ONLY)) {
        return Err(reject(SEE_ONLY_WORDS));
    }
    // Settings changes go through its own page, never a named action.
    if !only_scrolls(verb) && window_app(&path) == Some(SETTINGS_APP) {
        return Err(reject(SETTINGS_WORDS));
    }
    if desc.is_none() && !n.states.contains(States::ENABLED) {
        return Err(reject(NOT_NOW));
    }
    // The node's name counts, but not a window's title, and on a page what
    // Plutos marked on it (Task 44f): the helper reads the same words and
    // marks, by the same rule, when it checks again.
    let (label, app_risk) = match desc {
        Some(d) => (d.label.as_str(), d.risk),
        None => ("", Risk::Read),
    };
    let risk = app_risk.max(node_risk(verb, label, &path));
    let site = site_of(&path).map(str::to_string);
    let what = quoted(n, refs);
    let (mut preview, done) = match desc {
        None => (
            standard_preview(verb, &what, &params),
            standard_done(verb, &what),
        ),
        Some(d) => {
            let label = if d.label.trim().is_empty() {
                d.id.clone()
            } else {
                cap_words(&d.label, 60)
            };
            if on_node {
                (
                    format!("{label} on {what}"),
                    format!("Did \"{label}\" on {what}"),
                )
            } else {
                (label.clone(), format!("Did \"{label}\""))
            }
        }
    };
    let undoable = desc.is_some_and(|d| d.undo != UndoKind::None);
    let final_ = match risk {
        Risk::Send | Risk::Spend => true,
        Risk::Delete => !undoable,
        // A change its app says has no undo (a standard verb has no say).
        Risk::Change => desc.is_some_and(|d| d.undo == UndoKind::None),
        Risk::Read => false,
    };
    // On a page, the question names its site (Task 44f).
    if let Some(site) = &site {
        preview = format!("{preview} on {}", shown_site(site));
    }
    if final_ {
        preview = format!("{preview}. {CANT_UNDO}");
    }
    let label = match desc {
        Some(d) if !d.label.trim().is_empty() => cap_words(&d.label, 60),
        Some(d) => d.id.clone(),
        None => done.clone(),
    };
    let file_tokens = desc
        .map(|d| {
            d.params
                .iter()
                .filter(|p| p.kind == pap_schema::pb::ParamKind::FileToken as i32)
                .filter_map(|p| params.get(&p.name).and_then(|v| v.as_str()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let window = path.get(1).map(|w| (w.id, w.key.clone()));
    let undo = desc.map(|d| match d.undo {
        UndoKind::App if !takes_back(m, &path, verb) => UndoKind::Files,
        u => u,
    });
    Ok(PapPlan {
        node: Some(node),
        verb: verb.to_string(),
        params,
        risk,
        preview,
        done,
        undo,
        label,
        window,
        tab: tab_key(&path).map(str::to_string),
        file_tokens,
        cant_undo: final_,
        site,
    })
}

/// Judges an action against the PAP tree the model saw (Task 17), with the
/// built-in tiers. See [`judge_pap_in`].
pub fn judge_pap(
    action: &ComputerAction,
    mirror: &Mirror,
    refs: &Refs,
    never_show: &NeverShow,
) -> Verdict {
    judge_pap_in(action, mirror, refs, never_show, &Policy::defaults())
}

/// Judges an action against the PAP tree the model saw (the text loop
/// only), before `judge_text`; the stricter answer wins.
///
/// - A named action (`Act`, `Verb`) goes by its risk, the higher of the
///   app's and [`plutos_risk`], and the tier `screen.<risk>`: read and
///   change just happen; send, delete and spend always ask first.
/// - A click, drag or typing that would land in a Settings window or a
///   see-only part is refused; scrolling isn't.
/// - A click or drag at a point is for a canvas (Task 34): one that ends
///   anywhere else, or a drag from one canvas to another, asks first. (A click on a node with a press is made that
///   press before it is judged, so it never gets here.)
/// - Reading a password box, or anything hidden, is refused.
pub fn judge_pap_in(
    action: &ComputerAction,
    mirror: &Mirror,
    refs: &Refs,
    never_show: &NeverShow,
    policy: &Policy,
) -> Verdict {
    let m = mirror;
    let refuse_input = |path: Vec<&Node>| match input_refused(&path) {
        Some(w) => reject(w),
        None => Verdict::Allow,
    };
    match action {
        ComputerAction::Act { .. } | ComputerAction::Verb { .. } => {
            let plan = match plan_pap(action, m, refs, never_show) {
                Ok(p) => p,
                Err(v) => return v,
            };
            if let Some(v) = command_app_question(&plan, m, policy) {
                return v;
            }
            match policy.tier_for(screen_tier(plan.risk)) {
                // No undo at change or higher: never without a yes.
                Tier::JustDoesIt if plan.raises_for_no_undo() => Verdict::AskFirst {
                    preview: plan.preview,
                },
                Tier::JustDoesIt => Verdict::Allow,
                Tier::AsksFirst => Verdict::AskFirst {
                    preview: plan.preview,
                },
                Tier::Off => reject(SWITCHED_OFF),
                Tier::UserOnly => Verdict::HandOver {
                    reason: ONLY_YOU.into(),
                },
            }
        }
        ComputerAction::ReadText { node, .. } | ComputerAction::ReadChildren { node, .. } => {
            let Some(id) = refs.resolve(node) else {
                return reject(NOT_ON_SCREEN);
            };
            let path = path_to(m, id);
            match path.last() {
                None => reject(NOT_ON_SCREEN),
                Some(n)
                    if n.is_secure() || path.iter().any(|n| n.states.contains(States::HIDDEN)) =>
                {
                    reject(super::pap::CANT_READ_FIELD)
                }
                Some(_) if as_element(&path).is_some_and(|e| never_show.hides(&e)) => {
                    reject(NOT_ALLOWED)
                }
                Some(n) => match policy.tier_for(screen_tier(Risk::Read)) {
                    Tier::JustDoesIt => Verdict::Allow,
                    Tier::AsksFirst => Verdict::AskFirst {
                        preview: format!("Read {}", quoted(n, refs)),
                    },
                    Tier::Off => reject(SWITCHED_OFF),
                    Tier::UserOnly => Verdict::HandOver {
                        reason: ONLY_YOU.into(),
                    },
                },
            }
        }
        // A point is for a canvas (Task 34): a click that would have landed
        // on a node with a press was made that press before this; any other
        // point asks first.
        ComputerAction::Click {
            target: Target::Point(p),
            ..
        } => {
            let path = path_at(m, *p);
            match input_refused(&path) {
                Some(w) => reject(w),
                None if on_canvas(&path) => Verdict::Allow,
                None => Verdict::AskFirst {
                    preview: format!("Click at ({:.0}, {:.0}), {OFF_CANVAS}", p.x, p.y),
                },
            }
        }
        ComputerAction::Click {
            target: Target::Element(id),
            ..
        } => match refs.resolve(&id.0) {
            Some(n) => refuse_input(path_to(m, n)),
            None => Verdict::Allow,
        },
        ComputerAction::Drag { from, to } => {
            let (a, b) = (path_at(m, *from), path_at(m, *to));
            if let Some(w) = input_refused(&a).or_else(|| input_refused(&b)) {
                return reject(w);
            }
            // Both ends in one canvas: a drag from one to another (another
            // window's, even) asks.
            if on_canvas(&a) && canvas_of(&a) == canvas_of(&b) {
                return Verdict::Allow;
            }
            Verdict::AskFirst {
                preview: format!(
                    "Drag from ({:.0}, {:.0}) to ({:.0}, {:.0}), {OFF_CANVAS}",
                    from.x, from.y, to.x, to.y
                ),
            }
        }
        ComputerAction::Type { .. } | ComputerAction::Press { .. } => match m.focus() {
            Some(f) => refuse_input(path_to(m, f)),
            None => Verdict::Allow,
        },
        _ => Verdict::Allow,
    }
}

// ---- web pages (Task 44f) ----------------------------------------------------

/// A site as the person reads it (`mail.example.com`): its host and port,
/// in its own alphabet only when the person reads it, else `xn--` (KB
/// ADR-0042), as the site question, the cards and the looking dot name it.
pub fn shown_site(site: &str) -> String {
    pap_tree::Site::parse(site).map_or_else(|| site.to_string(), |s| s.shown_host())
}

/// Why a send, delete or spend on a web page goes to the person: its card
/// couldn't show the real button, or Plutos can't press it by name, and a
/// page's words alone can lie.
pub fn site_hand_over_words(site: &str) -> String {
    format!(
        "This needs you: I couldn't show you the real button on {}, so please press it yourself if it's what you want.",
        shown_site(site)
    )
}

/// What a session knows when it judges an action, besides the tree.
#[derive(Clone, Copy)]
pub struct Judging<'a> {
    /// What the person asked for: words typed from it are theirs.
    pub goal: &'a str,
    /// The sites whose pages this session has read (its mark): after one,
    /// a change anywhere but on that same site asks first.
    pub read: &'a BTreeSet<String>,
    /// What this session typed into pages as the person's own words: each
    /// word of the request is theirs as often as they wrote it.
    pub typed: &'a [String],
    /// The card numbers a mirror hid in values this session was shown, as
    /// shown (`****…`): text that writes one back is refused.
    pub hidden: &'a [String],
    /// The sites' rights, for what Plutos Browser may open (Task 45m);
    /// none: no rights gate.
    pub sites: Option<&'a dyn SiteRights>,
}

impl std::fmt::Debug for Judging<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Judging")
            .field("goal", &self.goal)
            .field("read", &self.read)
            .field("typed", &self.typed.len())
            .field("hidden", &self.hidden.len())
            .field("sites", &self.sites.is_some())
            .finish()
    }
}

static NOTHING_READ: BTreeSet<String> = BTreeSet::new();

impl Judging<'_> {
    /// No request, nothing read: typing into a page always asks.
    pub fn none() -> Judging<'static> {
        Judging {
            goal: "",
            read: &NOTHING_READ,
            typed: &[],
            hidden: &[],
            sites: None,
        }
    }
}

/// What a question about typing into a page says: the text, the field and
/// the site (Task 44f).
pub fn typing_preview(text: &str, what: &str, site: &str) -> String {
    format!(
        "Type \"{}\" into {what} on {}",
        cap_words(text, 300),
        shown_site(site)
    )
}

/// What a question asked because the session read a web page adds.
pub fn read_mark_words(read: &BTreeSet<String>) -> String {
    let sites: Vec<String> = read.iter().map(|s| shown_site(s)).collect();
    format!(
        "I read a web page in this task ({}), so I'm asking before I change anything.",
        sites.join(", ")
    )
}

/// Whether `text` is word for word from what the person asked (`goal`):
/// the same words in the same order, with any capitals and spacing, as
/// whole words (never cut inside a syllable). A line break submits a form,
/// so text holding one never is, and text with no words (spaces, which
/// press a focused button) never is either.
pub fn from_request(goal: &str, text: &str) -> bool {
    if text.contains(['\n', '\r']) || text.trim().is_empty() {
        return false;
    }
    let (goal, text) = (norm_words(goal), norm_words(text));
    goal.match_indices(&text).any(|(at, _)| {
        let before = goal[..at].chars().next_back();
        let after = goal[at + text.len()..].chars().next();
        !before.is_some_and(pap_tree::in_word) && !after.is_some_and(pap_tree::in_word)
    })
}

/// [`from_request`], with the words typed so far as the person's own
/// (`typed`, in this session) counted against the request: each word of it
/// is theirs as often as they wrote it, not once a step.
pub fn from_request_counted(goal: &str, typed: &[String], text: &str) -> bool {
    if !from_request(goal, text) {
        return false;
    }
    let mut left: Vec<String> = norm_words(goal).split(' ').map(str::to_string).collect();
    let mut take = |w: &str| match left.iter().position(|x| x == w) {
        Some(i) => {
            left.swap_remove(i);
            true
        }
        None => false,
    };
    for t in typed {
        for w in norm_words(t).split(' ').filter(|w| !w.is_empty()) {
            take(w);
        }
    }
    norm_words(text)
        .split(' ')
        .filter(|w| !w.is_empty())
        .all(&mut take)
}

/// `s` in small letters, its words apart by one space.
fn norm_words(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Roles a person types text into.
fn takes_text(n: &Node) -> bool {
    matches!(
        n.role,
        Role::TextInput
            | Role::MultilineTextInput
            | Role::SearchInput
            | Role::EmailInput
            | Role::NumberInput
            | Role::PasswordInput
            | Role::PhoneNumberInput
            | Role::UrlInput
            | Role::DateInput
            | Role::DateTimeInput
            | Role::WeekInput
            | Role::MonthInput
            | Role::TimeInput
            | Role::EditableComboBox
    )
}

/// Whether `n` is a page's document itself (the arrows there scroll it).
fn is_page_document(n: &Node) -> bool {
    n.site.is_some() || matches!(n.role, Role::RootWebArea | Role::Document)
}

/// Keys that only move the focus: free everywhere.
const FOCUS_KEYS: &[&str] = &["tab", "shift+tab"];
/// Keys that move inside what has focus: in a text field they move the
/// caret and on a page's document they scroll, but on any other control
/// they change its value (a select's option, a radio, a slider, a tab) or
/// reach the page's own shortcuts.
const CARET_KEYS: &[&str] = &[
    "up", "down", "left", "right", "home", "end", "pageup", "pagedown",
];

/// Whether pressing `combo` with `focus` (none when unknown) may change
/// something: Tab never does; the caret keys don't in a text field or on a
/// page's document; everything else may.
fn key_changes(combo: &str, focus: Option<&Node>) -> bool {
    let combo = combo.trim().to_lowercase();
    if FOCUS_KEYS.contains(&combo.as_str()) {
        return false;
    }
    if CARET_KEYS.contains(&combo.as_str()) {
        return !focus.is_some_and(|n| takes_text(n) || is_page_document(n));
    }
    true
}

/// What a raw action on a page presses (Task 44f), judged as a press of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagePress {
    /// The node it presses: under a click (any button, any count), the
    /// deepest node with actions; for typing, Enter or Space, a focus that
    /// takes no text.
    Node(u64),
    /// A click on a page where no node that does anything is found.
    Nothing,
}

/// The press a raw click, `Type`, Enter or Space on a web page comes to
/// (Task 44f): None off a page, or typing into a field that takes text.
pub fn page_press(action: &ComputerAction, m: &Mirror, refs: &Refs) -> Option<PagePress> {
    let path: Vec<&Node> = match action {
        ComputerAction::Click {
            target: Target::Element(id),
            ..
        } => path_to(m, refs.resolve(&id.0)?),
        ComputerAction::Click {
            target: Target::Point(p),
            ..
        } => path_at(m, *p),
        ComputerAction::Type { .. } => path_to(m, m.focus()?),
        ComputerAction::Press { combo }
            if matches!(combo.trim().to_lowercase().as_str(), "enter" | "space") =>
        {
            path_to(m, m.focus()?)
        }
        _ => return None,
    };
    site_of(&path)?;
    if matches!(action, ComputerAction::Click { .. }) {
        // Up from the spot, no higher than the page: the first node that
        // does anything is the one pressed.
        let Some(n) = path
            .iter()
            .rev()
            .take_while(|n| n.site.is_none() && n.role != Role::Window)
            .find(|n| !n.actions.is_empty())
        else {
            return Some(PagePress::Nothing);
        };
        // A label presses the control it labels: that is what is judged.
        if n.role == Role::Label {
            return Some(labelled(m, n).map_or(PagePress::Nothing, PagePress::Node));
        }
        return Some(PagePress::Node(n.id));
    }
    let focus = path.last()?;
    (!takes_text(focus)).then_some(PagePress::Node(focus.id))
}

/// The question for a press of node `id` (at the end of `path`) on `site`:
/// the named press's own words when it plans, else plain ones.
fn press_preview(
    id: u64,
    path: &[&Node],
    site: &str,
    mirror: &Mirror,
    refs: &Refs,
    never_show: &NeverShow,
) -> String {
    let act = ComputerAction::Act {
        node: format!("#{id}"),
        action: "press".into(),
        params: serde_json::json!({}),
        wait_for: None,
    };
    plan_pap(&act, mirror, refs, never_show).map_or_else(
        |_| {
            let what = path.last().map_or_else(String::new, |n| quoted(n, refs));
            format!("Press {what} on {}", shown_site(site))
        },
        |p| p.preview,
    )
}

/// The control a label on a page presses when clicked (Task 44f), judged
/// as the riskiest of every control it labels: each node whose
/// `LabelledBy` names it, and each control inside it (a page can name a
/// harmless box first while the label activates a submit). None when it
/// labels nothing Plutos can find.
fn labelled(m: &Mirror, label: &Node) -> Option<u64> {
    let mut all: Vec<u64> = m
        .iter()
        .filter(|n| {
            n.relations.iter().any(|r| {
                r.kind == pap_tree::RelationKind::LabelledBy && r.targets.contains(&label.id)
            })
        })
        .map(|n| n.id)
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut stack: Vec<u64> = label.children.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(n) = m.node(id) else { continue };
        if !n.actions.is_empty() {
            all.push(id);
        }
        stack.extend(n.children.iter().rev().copied());
    }
    all.into_iter()
        .max_by_key(|id| node_risk("press", "", &path_to(m, *id)))
}

/// What a refusal says when text holds a card number a mirror hid.
pub const HIDDEN_CARD_WORDS: &str =
    "That text holds a card number I can't see, so I didn't write it.";

/// The places on screen `action` acts on (paths in `m`, root first): the
/// node a named action or a click names, the spot a click or drag lands,
/// the focus for keys. A path is empty where it lands on nothing known.
fn places<'a>(action: &ComputerAction, m: &'a Mirror, refs: &Refs) -> Vec<Vec<&'a Node>> {
    let at_ref = |r: &str| refs.resolve(r).map(|id| path_to(m, id)).unwrap_or_default();
    match action {
        ComputerAction::Act { node, .. } => vec![at_ref(node)],
        ComputerAction::Verb { window, .. } => {
            vec![window.as_deref().map(at_ref).unwrap_or_default()]
        }
        ComputerAction::Click {
            target: Target::Element(id),
            ..
        } => vec![at_ref(&id.0)],
        ComputerAction::Click {
            target: Target::Point(p),
            ..
        } => vec![path_at(m, *p)],
        ComputerAction::Drag { from, to } => vec![path_at(m, *from), path_at(m, *to)],
        ComputerAction::Type { .. } | ComputerAction::Press { .. } => {
            vec![m.focus().map(|f| path_to(m, f)).unwrap_or_default()]
        }
        _ => Vec::new(),
    }
}

/// Whether `action` may change something: anything but looking, reading,
/// scrolling, focusing and Tab. With no focus known, the caret keys count
/// too (they change a select, a radio or a slider); see `changes_at`.
pub fn changes(action: &ComputerAction) -> bool {
    match action {
        ComputerAction::Act { action, .. } => !only_scrolls(action) && action != "focus",
        ComputerAction::Verb { .. }
        | ComputerAction::Click { .. }
        | ComputerAction::Drag { .. }
        | ComputerAction::Type { .. } => true,
        ComputerAction::Press { combo } => key_changes(combo, None),
        _ => false,
    }
}

/// [`changes`], with the focus `m` has: the caret keys in a text field or
/// on a page's document change nothing.
fn changes_at(action: &ComputerAction, m: &Mirror) -> bool {
    match action {
        ComputerAction::Press { combo } => key_changes(combo, m.focus().and_then(|f| m.node(f))),
        _ => changes(action),
    }
}

/// The text `action` would put into a field: a `set_value`'s value, or
/// what is typed.
fn typed_text(action: &ComputerAction) -> Option<String> {
    match action {
        ComputerAction::Act { action, params, .. } if action == "set_value" => {
            match params.get("value") {
                Some(serde_json::Value::String(t)) => Some(t.clone()),
                Some(v) => Some(v.to_string()),
                None => None,
            }
        }
        ComputerAction::Type { text } => Some(text.clone()),
        _ => None,
    }
}

/// What `action` does, for a question that has no words of its own.
fn what_it_does(action: &ComputerAction, path: &[&Node], refs: &Refs) -> String {
    let what = path
        .last()
        .map_or_else(|| "something on screen".to_string(), |n| quoted(n, refs));
    match action {
        ComputerAction::Act { action, params, .. } => standard_preview(action, &what, params),
        ComputerAction::Verb { verb, .. } => format!("Do \"{}\"", cap_words(verb, 60)),
        ComputerAction::Click { .. } => format!("Click {what}"),
        ComputerAction::Drag { .. } => format!("Drag {what}"),
        ComputerAction::Type { .. } => format!("Type into {what}"),
        ComputerAction::Press { combo } => {
            format!("Press {} in {what}", combo.trim().to_lowercase())
        }
        _ => what,
    }
}

/// [`judge_pap_in`], then the rules for web pages (Task 44f), which need
/// what the session knows (`j`):
///
/// - Typing is sending: text put into a page (a `set_value` there, or keys
///   to a focus there) asks first, showing the text and the site, unless
///   it is word for word from what the person asked ([`from_request`]).
///   Enter, space and paste in a page ask too: they submit, press or type.
/// - After reading a page, the session is marked: a change anywhere but on
///   that same site asks first, even one that would just happen. With two
///   sites read, every change asks.
///
/// A refusal or a hand-over stands; a question gets the reasons added.
pub fn judge_pap_with(
    action: &ComputerAction,
    mirror: &Mirror,
    refs: &Refs,
    never_show: &NeverShow,
    policy: &Policy,
    j: &Judging,
) -> Verdict {
    let v = judge_pap_in(action, mirror, refs, never_show, policy);
    if matches!(v, Verdict::Reject { .. } | Verdict::HandOver { .. }) {
        return v;
    }
    // What Plutos Browser opens is judged by where it goes (Task 45m),
    // the session's mark included.
    match open_address(action, mirror, refs, never_show) {
        Err(no) => return no,
        Ok(Some(url)) => {
            return match judge_open(&url, j.goal, j.read, j.sites) {
                OpenVerdict::Go => v,
                OpenVerdict::Ask(preview) => Verdict::AskFirst { preview },
                OpenVerdict::Refuse(reason) => Verdict::Reject { reason },
            };
        }
        Ok(None) => {}
    }
    let places = places(action, mirror, refs);
    // Nothing lands in a closed part of a page (another site's frame, a
    // page not allowed): the helper refuses it too (Task 44a).
    let closed = |n: &&Node| {
        n.states.contains(States::HIDDEN)
            && (n.site.is_some() || matches!(n.role, Role::RootWebArea | Role::Document))
    };
    if changes_at(action, mirror) && places.iter().any(|p| p.iter().any(closed)) {
        return reject(NO_ACT_SITE_WORDS);
    }
    // A card number a mirror hid, as a value this session was shown held
    // it, is never written back in its place.
    if let Some(text) = typed_text(action)
        && j.hidden.iter().any(|h| text.contains(h.as_str()))
    {
        return reject(HIDDEN_CARD_WORDS);
    }
    let empty: Vec<&Node> = Vec::new();
    let first = places.first().unwrap_or(&empty);
    let mut why: Option<String> = None;
    if let Some(site) = site_of(first) {
        let what = first
            .last()
            .map_or_else(|| "what has focus".to_string(), |n| quoted(n, refs));
        // A press of a send or more (by a click of any kind, or a key on a
        // control): asked as that press. The session does it by name, with
        // its card.
        let send_press = match page_press(action, mirror, refs) {
            Some(PagePress::Node(id)) => {
                let path = path_to(mirror, id);
                (node_risk("press", "", &path) >= Risk::Send)
                    .then(|| press_preview(id, &path, site, mirror, refs, never_show))
            }
            Some(PagePress::Nothing) => Some(format!(
                "{} on {}: I can't tell what is there",
                what_it_does(action, first, refs),
                shown_site(site)
            )),
            None => None,
        };
        // Keys on an outside page, whatever has focus (Task 44f): only plain
        // text into a proven text field may go without a question, when it
        // is the person's own words. Every other key (Enter, Space, Delete,
        // Backspace, a shortcut, a chord) asks; so does text typed anywhere
        // but a text field. Moving around (Tab, the arrows) doesn't.
        let field = first.last().is_some_and(|n| takes_text(n));
        let keys = match action {
            ComputerAction::Type { text } => (!field
                || !from_request_counted(j.goal, j.typed, text))
            .then(|| typing_preview(text, &what, site)),
            ComputerAction::Press { combo } => {
                key_changes(combo, first.last().copied()).then(|| {
                    format!(
                        "Press {} in {what} on {}",
                        combo.trim().to_lowercase(),
                        shown_site(site)
                    )
                })
            }
            ComputerAction::Act { action: verb, .. } if verb == "set_value" => typed_text(action)
                .filter(|t| !from_request_counted(j.goal, j.typed, t))
                .map(|t| typing_preview(&t, &what, site)),
            _ => None,
        };
        why = send_press.or(keys);
    }
    // A link that leaves its page's site takes the tab there: it lands on
    // that site (or on what isn't a website), not on the page it is on.
    let only_read = |s: &str| j.read.len() == 1 && j.read.contains(s);
    let leaves =
        link_leads_to(action, mirror, refs).is_some_and(|to| !to.as_deref().is_some_and(only_read));
    let marked = !j.read.is_empty()
        && changes_at(action, mirror)
        && (leaves || !places.iter().all(|p| site_of(p).is_some_and(only_read)));
    if marked {
        let words = read_mark_words(j.read);
        let base = match (&why, &v) {
            (Some(w), _) => w.clone(),
            (None, Verdict::AskFirst { preview }) => preview.clone(),
            (None, _) => match action {
                ComputerAction::Act { .. } | ComputerAction::Verb { .. } => {
                    plan_pap(action, mirror, refs, never_show)
                        .map_or_else(|_| what_it_does(action, first, refs), |p| p.preview)
                }
                _ => what_it_does(action, first, refs),
            },
        };
        why = Some(format!("{base}. {words}"));
    }
    match why {
        Some(preview) => Verdict::AskFirst { preview },
        None => v,
    }
}

// ---- Plutos Browser: what may be opened (Task 45m) ---------------------------

/// What a session knows of the sites' rights, for [`judge_open`].
pub trait SiteRights {
    /// Whether the person lets Plutos see `site` (`pap_tree::Site` as it
    /// writes it): None while it hasn't been asked.
    fn may_see(&self, site: &str) -> Option<bool>;
}

/// What [`judge_open`] says of an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenVerdict {
    Go,
    /// Asks first, with this question.
    Ask(String),
    /// Never, for this reason.
    Refuse(String),
}

/// The verb that opens an address in Plutos Browser.
pub const OPEN_VERB: &str = "browser.open";

/// Why an address that isn't a website's is never opened.
pub const OPEN_NOT_A_WEBSITE: &str =
    "I can only open a website's address (https), so I didn't open it.";

/// Why a site the person said no to is never opened.
pub const OPEN_SITE_REFUSED: &str = "You haven't let me see that site, so I didn't open it.";

/// What a question about an address adds when it carries words the person
/// didn't write.
pub const OPEN_CARRIES_WORDS: &str = "Its address carries words you didn't write.";

/// A part of an address's path longer than this, or with anything encoded
/// in it, is read as words it carries.
const PLAIN_PATH_PART: usize = 40;

/// Whether `browser.open` may open `url` (Task 45m), for a session asked
/// `request_words` that has read the pages of `read`, with the sites'
/// `rights` (none: no rights gate):
///
/// - only a website's address: `https`, or `http` on this computer (the
///   rule of `pap_tree::Site`), with no sign-in in it; never a file, a
///   script, data or any other kind;
/// - never a site the person said no to (or one never shown);
/// - an address whose query or fragment holds words that aren't word for
///   word from the request, or whose path has a long or encoded part, asks
///   first: an address is a way to send what the assistant knows;
/// - once a page was read (the session's mark), an address on any site but
///   the one read asks first, as any change elsewhere does.
pub fn judge_open(
    url: &str,
    request_words: &str,
    read: &BTreeSet<String>,
    rights: Option<&dyn SiteRights>,
) -> OpenVerdict {
    let url = url.trim();
    let Some(site) = pap_tree::Site::from_url(url) else {
        return OpenVerdict::Refuse(OPEN_NOT_A_WEBSITE.into());
    };
    if authority(url).contains('@') {
        return OpenVerdict::Refuse(OPEN_NOT_A_WEBSITE.into());
    }
    if rights.and_then(|r| r.may_see(site.as_str())) == Some(false) {
        return OpenVerdict::Refuse(OPEN_SITE_REFUSED.into());
    }
    let mut reasons: Vec<String> = Vec::new();
    if carried_words(url)
        .iter()
        .any(|w| !from_request(request_words, w))
    {
        reasons.push(OPEN_CARRIES_WORDS.into());
    }
    // Marked: anywhere but the one site read asks.
    let only_that_site = read.len() == 1 && read.contains(site.as_str());
    if !read.is_empty() && !only_that_site {
        reasons.push(read_mark_words(read));
    }
    if reasons.is_empty() {
        return OpenVerdict::Go;
    }
    OpenVerdict::Ask(format!(
        "Open {} on {}. {}",
        cap_words(url, 300),
        shown_site(site.as_str()),
        reasons.join(" ")
    ))
}

/// The authority of `url` (`user@host:port`): what is between `//` and the
/// path.
fn authority(url: &str) -> &str {
    let rest = url.split_once("//").map_or("", |(_, r)| r);
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    &rest[..end]
}

/// The words an address carries past its site: each query value (and a
/// key that isn't a short plain name), the fragment, and each part of the
/// path that is long or has anything encoded in it, decoded.
fn carried_words(url: &str) -> Vec<String> {
    let rest = url.split_once("//").map_or("", |(_, r)| r);
    let rest = &rest[authority(url).len()..];
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut out = Vec::new();
    for part in path.split(['/', '\\']) {
        if part.len() > PLAIN_PATH_PART || part.contains('%') {
            out.push(decoded(part, false));
        }
    }
    for pair in query.split(['&', ';']) {
        let (key, value) = pair.split_once('=').unwrap_or(("", pair));
        let plain_key = key.len() <= 16
            && key.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'[' | b']')
            });
        if !plain_key {
            out.push(decoded(key, true));
        }
        out.push(decoded(value, true));
    }
    out.push(decoded(fragment, false));
    out.retain(|w| !w.trim().is_empty());
    out
}

/// `s` with its `%XX` escapes (and, in a query, `+`) decoded.
fn decoded(s: &str, query: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len()
                && b[i + 1].is_ascii_hexdigit()
                && b[i + 2].is_ascii_hexdigit() =>
            {
                let hex = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
                out.push(hex(b[i + 1]) * 16 + hex(b[i + 2]));
                i += 3;
                continue;
            }
            b'+' if query => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The address `action` would open in Plutos Browser (`browser.open` on a
/// site reader's window): `Ok(None)` for any other action, `Err` for one
/// whose address isn't written correctly.
fn open_address(
    action: &ComputerAction,
    m: &Mirror,
    refs: &Refs,
    never_show: &NeverShow,
) -> Result<Option<String>, Verdict> {
    let verb = match action {
        ComputerAction::Act { action, .. } => action.as_str(),
        ComputerAction::Verb { verb, .. } => verb.as_str(),
        _ => return Ok(None),
    };
    if verb != OPEN_VERB {
        return Ok(None);
    }
    let Ok(plan) = plan_pap(action, m, refs, never_show) else {
        return Ok(None);
    };
    if !opens_a_page(&plan) {
        return Ok(None);
    }
    match plan.params.get("url").and_then(|u| u.as_str()) {
        Some(url) => Ok(Some(url.to_string())),
        None => Err(reject(BAD_PARAMS)),
    }
}

/// Whether `plan` opens an address in a site reader's window (Plutos
/// Browser's `browser.open`): a web step, which changes no file, so it
/// takes no file snapshot.
pub fn opens_a_page(plan: &PapPlan) -> bool {
    plan.verb == OPEN_VERB && plan.app().is_some_and(pap_tree::reads_sites)
}

/// The site a press by `action` takes the tab to when it is a link that
/// leaves its page's site (`pap_tree::link_destination`): `Some(None)` for
/// an address that isn't a website, None for anything else.
fn link_leads_to(action: &ComputerAction, m: &Mirror, refs: &Refs) -> Option<Option<String>> {
    let id = match action {
        ComputerAction::Act { node, action, .. } if action == "press" => refs.resolve(node)?,
        _ => match page_press(action, m, refs)? {
            PagePress::Node(id) => id,
            PagePress::Nothing => return None,
        },
    };
    let path = path_to(m, id);
    pap_tree::link_destination(path.last()?, site_of(&path))
}

/// Whether a yes to a question that says `preview`, with `notes` on its
/// card, must come from this computer: one whose card says so (a send,
/// delete or spend on a web page, Task 44f), and every spend, in an app as
/// on a page, judged by the question's own words as `plutos_risk` reads
/// them, whatever made the question (D6). A phone's yes never pays for
/// anything: its approval says nothing of the amount or who is paid.
pub fn approve_on_computer_only(preview: &str, notes: &[String]) -> bool {
    notes.iter().any(|n| n == crate::ipc::APPROVE_ON_COMPUTER)
        || plutos_risk("", "", preview) >= Risk::Spend
}
