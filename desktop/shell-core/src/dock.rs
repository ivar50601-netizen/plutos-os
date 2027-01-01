//! The dock's pure logic (GTK-free, tested on any host):
//!
//! - which apps it shows: pinned apps that are installed, with their open
//!   windows, then running apps that aren't pinned ([`dock_apps`]);
//! - the card for each of agentd's answers ([`card_for`]), with agentd's
//!   words and lists made plain but kept whole;
//! - [`DockAgent`]: one approve or decline per approval card (and only for
//!   cards the host put on the dock) and one undo per change, whatever the
//!   page sends; which ask is newest, so a late answer never replaces a
//!   newer one; and whether a card's change is still the latest one
//!   reported (P4: an old agentd can only undo its latest); and the
//!   approvals still waiting for an answer, which a new dock page is shown
//!   again ([`DockAgent::replay`]).
//!
//! Window titles and app ids are outside text: they reach the dock only
//! through [`plain_text`] and are never sent to agentd.

use std::collections::{HashMap, HashSet};

use pikko_bridge::{AgentCard, DEFAULT_APPROVE_LABEL, DockApp, Event};
use pikko_ipc::Response;
use uuid::Uuid;

use crate::agent::{AgentDown, AgentSignal, UNREADABLE_REPLY};
use crate::appmatch::{AppEntry, match_app};
use crate::menubar::{MAX_APP_NAME, MAX_DETAIL, cut_graphemes, plain_text};
use crate::toplevel::Toplevel;

/// The height the dock reserves along the bottom of the main screen
/// (its exclusive zone), in logical pixels.
pub const DOCK_HEIGHT: u32 = 96;

/// The thin strip along the bottom edge that takes pointer events while the
/// dock hides itself (Settings: "Automatically hide and show the dock"), in
/// logical pixels. The pointer resting on it brings the dock up. The page's
/// copy is `HOT_STRIP` in `surfaces/dock/index.tsx`.
pub const DOCK_HOT_STRIP: u32 = 3;

/// What the dock reserves along the bottom edge: its height, or nothing
/// while it hides itself (windows then use the whole screen).
pub fn reserved_height(autohide: bool) -> u32 {
    if autohide { 0 } else { DOCK_HEIGHT }
}

/// How tall the dock surface's input region is when the page hasn't said
/// (a keyboard just taken back): the dock's whole strip, or only the hot
/// strip while it hides itself.
pub fn resting_input_height(autohide: bool) -> u32 {
    if autohide {
        DOCK_HOT_STRIP
    } else {
        DOCK_HEIGHT
    }
}

/// The dock page's query: the screen's (`?output=<connector>`, possibly
/// empty) and, while the dock hides itself, `autohide=1`, so the page
/// starts out of sight instead of showing for a moment.
pub fn page_query(base: &str, autohide: bool) -> String {
    if !autohide {
        return base.to_owned();
    }
    if base.is_empty() {
        "?autohide=1".to_owned()
    } else {
        format!("{base}&autohide=1")
    }
}

/// `org.pikkoos.shell pinned-apps` by default. Ids that aren't installed
/// are skipped (Firefox is one or the other of the third and fourth).
pub const DEFAULT_PINNED: [&str; 7] = [
    "org.pikkoos.Files.desktop",
    "org.pikkoos.Terminal.desktop",
    "firefox_firefox.desktop",
    "firefox.desktop",
    "org.pikkoos.Notes.desktop",
    "org.pikkoos.Office.desktop",
    "org.pikkoos.Calculator.desktop",
];

/// The desktop ids of the apps Office replaced. A pin of one is Office's pin:
/// the old entries still exist (hidden, and they run Office), but the dock
/// shows and launches Office, so a person's pinned Docs, Sheets or Slides
/// becomes the one Office icon, and never twice.
pub const OFFICE_ALIASES: [&str; 3] = [
    "org.pikkoos.Docs.desktop",
    "org.pikkoos.Sheets.desktop",
    "org.pikkoos.Slides.desktop",
];

/// `id`, or Office's id when it is one of [`OFFICE_ALIASES`].
pub fn canonical_pin(id: &str) -> &str {
    if OFFICE_ALIASES.contains(&id) {
        "org.pikkoos.Office.desktop"
    } else {
        id
    }
}

/// A card's message (graphemes).
pub const MAX_CARD_MESSAGE: usize = 2000;
/// An approval card's summary and each item of its lists (graphemes).
pub const MAX_CARD_ITEM: usize = 500;
/// The approve button's text (graphemes).
pub const MAX_APPROVE_LABEL: usize = 60;
/// How many windows' details an app's hover lists.
const MAX_DETAIL_LINES: usize = 3;

/// The words when a page answers an approval card a second time.
pub const ALREADY_ANSWERED: &str = "You already answered this.";
/// The words when a page asks to undo a change a second time.
pub const ALREADY_UNDONE: &str = "That's already being put back.";

/// The dock's apps: `(pinned, running)`.
///
/// - `pinned`: the user's list, in order, each id once, only ids in
///   `launchable` (installed entries that may be shown); each with its
///   open windows.
/// - `running`: windows of apps that aren't pinned, grouped by app, in the
///   order their first window opened. A window is named after its
///   installed app (`apps`, as [`match_app`] finds it), else its app id's
///   last part, never its title; `desktop_id` is set only when that app is
///   in `launchable`.
pub fn dock_apps(
    pinned: &[String],
    apps: &[AppEntry],
    launchable: &[String],
    windows: &[Toplevel],
) -> (Vec<DockApp>, Vec<DockApp>) {
    let can_launch = |id: &str| launchable.iter().any(|l| l == id);
    let name_of = |id: &str| {
        apps.iter()
            .find(|a| a.id == id)
            .map(|a| plain_text(&a.name, MAX_APP_NAME))
            .filter(|n| !n.is_empty())
    };

    let mut pins: Vec<Group> = Vec::new();
    for id in pinned {
        let id = &canonical_pin(id).to_owned();
        if !can_launch(id) || pins.iter().any(|g| g.key == Key::App(id.clone())) {
            continue;
        }
        let Some(name) = name_of(id) else { continue };
        pins.push(Group::new(Key::App(id.clone()), name, Some(id.clone())));
    }

    let mut running: Vec<Group> = Vec::new();
    for w in windows {
        let app_id = w.app_id.trim();
        let matched = match_app(app_id, apps);
        let key = match &matched {
            Some(id) => Key::App(id.clone()),
            None => Key::Raw(app_id.to_owned()),
        };
        if let Some(g) = pins.iter_mut().find(|g| g.key == key) {
            g.add(w);
            continue;
        }
        if let Some(g) = running.iter_mut().find(|g| g.key == key) {
            g.add(w);
            continue;
        }
        let name = matched
            .as_deref()
            .and_then(name_of)
            .unwrap_or_else(|| fallback_name(app_id));
        let launch = matched.filter(|id| can_launch(id));
        let mut g = Group::new(key, name, launch);
        g.add(w);
        running.push(g);
    }

    (
        pins.into_iter().map(Group::into_app).collect(),
        running.into_iter().map(Group::into_app).collect(),
    )
}

/// A window's name when no installed app matches: its app id's last
/// dotted part ("org.example.TestApp" → "TestApp").
pub(crate) fn fallback_name(app_id: &str) -> String {
    let last = app_id.rsplit('.').next().unwrap_or_default();
    let name = plain_text(last, MAX_APP_NAME);
    if name.is_empty() {
        "Window".to_owned()
    } else {
        name
    }
}

/// What a window's line in its app's hover says: its real app id and title.
fn window_detail(w: &Toplevel) -> Option<String> {
    let id = plain_text(&w.app_id, MAX_DETAIL);
    let title = plain_text(&w.title, MAX_DETAIL);
    let line = match (id.is_empty(), title.is_empty()) {
        (true, true) => return None,
        (false, true) => id,
        (true, false) => title,
        (false, false) => format!("{id} · {title}"),
    };
    Some(plain_text(&line, MAX_DETAIL))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    /// An installed app, by desktop id.
    App(String),
    /// Windows no installed app matches, by their app id.
    Raw(String),
}

struct Group {
    key: Key,
    name: String,
    desktop_id: Option<String>,
    windows: Vec<u32>,
    active: Option<u32>,
    details: Vec<String>,
}

impl Group {
    fn new(key: Key, name: String, desktop_id: Option<String>) -> Group {
        Group {
            key,
            name,
            desktop_id,
            windows: Vec::new(),
            active: None,
            details: Vec::new(),
        }
    }

    fn add(&mut self, w: &Toplevel) {
        self.windows.push(w.id);
        if w.activated {
            self.active = Some(w.id);
        }
        if let Some(d) = window_detail(w) {
            self.details.push(d);
        }
    }

    fn into_app(self) -> DockApp {
        let more = self.details.len().saturating_sub(MAX_DETAIL_LINES);
        let mut lines: Vec<String> = self.details.into_iter().take(MAX_DETAIL_LINES).collect();
        if more > 0 {
            lines.push(format!("and {more} more"));
        }
        DockApp {
            desktop_id: self.desktop_id,
            name: self.name,
            detail: (!lines.is_empty()).then(|| lines.join("\n")),
            windows: self.windows,
            active_window: self.active,
            never_show: None,
        }
    }
}

/// The transient scope an app the shell could only start through GIO runs
/// in: `app-pikko-<id>-<rand>.scope`, systemd's `app-<launcher>-<id>-<N>`
/// scope form, `<id>` as [`unit_app_part`] writes it and `<rand>` eight
/// decimal digits (`rand` modulo 10^8, so an N: the compositor and the
/// helper name a scope's app only when N is all digits). The usual unit is
/// a service ([`crate::appstart::app_unit_name`]).
pub fn app_scope_name(desktop_id: &str, rand: u32) -> String {
    let n = rand % 100_000_000;
    format!("app-pikko-{}-{n:08}.scope", unit_app_part(desktop_id))
}

/// A desktop id as the `<id>` of an app unit's name: without `.desktop`,
/// with `-` (it separates the parts) and every character systemd doesn't
/// allow in a unit name, `@` included, written as `\xNN`.
pub fn unit_app_part(desktop_id: &str) -> String {
    let id = desktop_id.strip_suffix(".desktop").unwrap_or(desktop_id);
    let mut escaped = String::new();
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':') {
            escaped.push(char::from(b));
        } else {
            escaped.push_str(&format!("\\x{b:02x}"));
        }
    }
    escaped
}

/// agentd's words as a card shows them: each line made plain
/// ([`plain_text`]: no control or bidi characters), line breaks kept,
/// white space around trimmed, and cut with "…" after `max` graphemes.
pub fn card_text(s: &str, max: usize) -> String {
    let lines: Vec<String> = s.split('\n').map(|l| plain_text(l, usize::MAX)).collect();
    cut_graphemes(lines.join("\n").trim(), max)
}

/// The card for an answer to an ask, an approve or an undo. agentd's lists
/// are kept whole and in order (asks-first shows exactly what changes);
/// only each item's text is made plain.
pub fn card_for(r: Result<Response, AgentDown>) -> AgentCard {
    let item = |s: &String| card_text(s, MAX_CARD_ITEM);
    match r {
        Err(AgentDown) => AgentCard::AssistantOff { safe_mode: None },
        Ok(Response::Done {
            message,
            place,
            change_id,
            ..
        }) => AgentCard::Done {
            message: card_text(&message, MAX_CARD_MESSAGE),
            place,
            change_id,
        },
        Ok(Response::NeedsApproval {
            id,
            summary,
            details,
            not_run,
            approve_label,
            place,
        }) => {
            let label = approve_label
                .map(|l| plain_text(&l, MAX_APPROVE_LABEL))
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| DEFAULT_APPROVE_LABEL.to_owned());
            AgentCard::NeedsApproval {
                id,
                summary: card_text(&summary, MAX_CARD_ITEM),
                details: details.iter().map(item).collect(),
                not_run: not_run.iter().map(item).collect(),
                approve_label: label,
                place,
                always_label: None,
                decline_label: None,
                picture: None,
            }
        }
        Ok(Response::Refused { message, .. }) => AgentCard::Refused {
            message: card_text(&message, MAX_CARD_MESSAGE),
        },
        Ok(Response::Error { message }) => AgentCard::Error {
            message: card_text(&message, MAX_CARD_MESSAGE),
        },
        Ok(_) => AgentCard::Error {
            message: UNREADABLE_REPLY.to_owned(),
        },
    }
}

/// The dock's side of agentd: what was put on the dock, what was answered.
///
/// Only the user's asks are a sequence: every ask ([`begin`]) gets a
/// number, only the newest one's answer is shown ([`finish`]), and its
/// `Working` lines only until then ([`show_working`]). Nothing else touches
/// that sequence: an approve's or an undo's answer is the answer to the
/// card clicked ([`settle`]), a decline has none, and agentd's own cards
/// (pushed approvals, safe mode, an agentd too old) come on their own
/// ([`on_signal`]); the dock queues them, so no card is ever lost.
///
/// [`begin`]: DockAgent::begin
/// [`finish`]: DockAgent::finish
/// [`show_working`]: DockAgent::show_working
/// [`settle`]: DockAgent::settle
/// [`on_signal`]: DockAgent::on_signal
#[derive(Debug, Default)]
pub struct DockAgent {
    seq: u64,
    settled: bool,
    /// Approval ids put on the dock (an ask's answer, an approve's answer,
    /// or pushed by agentd), with where each came from: the only ones the
    /// dock may answer.
    offered: HashMap<Uuid, CardOrigin>,
    /// The approvals on the dock not answered yet, oldest first (at most
    /// [`MAX_UNANSWERED`]): a dock page made again (the main display
    /// changed, a screen was plugged in, the web process died) or not
    /// ready yet when one came is given them again ([`replay`](Self::replay)).
    unanswered: Vec<(CardOrigin, AgentCard)>,
    /// Approval ids already approved or declined from this shell.
    answered: HashSet<Uuid>,
    /// Change ids an undo was already sent for.
    undone: HashSet<Uuid>,
    /// The latest change agentd reported (a `Done` with a change id, or a
    /// `Changed` event).
    latest_change: Option<Uuid>,
    safe_mode: Option<String>,
    too_old: bool,
    /// Questions that take a third answer that is kept ("Always", an app's
    /// first-use question), from agentd's `PapAsk`: their Always and
    /// decline words (at most [`MAX_UNANSWERED`]).
    always: Vec<(Uuid, String, String)>,
    /// What a risky screen step would press, from agentd's
    /// `QuestionPicture` just before its question: a PNG as base64 text (at
    /// most [`MAX_UNANSWERED`]), until it moves onto its card or the
    /// question closes. Only this computer's card shows it.
    pictures: Vec<(Uuid, String)>,
}

/// [`DockAgent::chat`]'s answer: the chat's card, and the card the dock
/// queues (an approval), if any.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatAnswer {
    pub reply: AgentCard,
    pub queue: Option<AgentCard>,
}

/// The words when an approval that was never on the dock is answered.
pub const NOT_OFFERED: &str = "That question isn't on the dock.";
/// "Always" for a question that doesn't offer it.
pub const NO_ALWAYS: &str = "That question can't be answered with Always.";

/// The longest picture an approval card takes, as base64 text; a longer
/// one (or one that isn't base64) is left out and the card shows none.
pub const MAX_CARD_PICTURE: usize = 384 * 1024;

/// True for base64 text a card may show as a PNG: at most
/// [`MAX_CARD_PICTURE`] long, and nothing but the base64 alphabet.
pub fn card_picture_ok(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_CARD_PICTURE
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

/// How many unanswered approvals the dock is given again, at most (the
/// oldest go first; one dropped is never approved, only no longer shown).
pub const MAX_UNANSWERED: usize = 16;

/// Where an approval on the dock came from, which says where the dock
/// shows it: in front (the answer to the dock's own ask, or to a card
/// answered there), or queued behind it (agentd's own, or asked for in the
/// command bar's AI chat or by the Bin's Put back).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardOrigin {
    Ask,
    Pushed,
    Chat,
}

impl DockAgent {
    pub fn new() -> Self {
        DockAgent::default()
    }

    /// A new ask: its answer replaces the answer to any older ask.
    pub fn begin(&mut self) -> u64 {
        // The dock's card in front is the new ask's from now ("Thinking…"
        // replaces it): an approval there is no longer shown.
        self.unanswered.retain(|(o, _)| *o != CardOrigin::Ask);
        self.begin_home()
    }

    /// A new ask on the home, as [`begin`](Self::begin), but its older
    /// questions stay: the home's thread keeps their cards, which can still
    /// be answered, so they still wait (the menu bar's mark).
    pub fn begin_home(&mut self) -> u64 {
        self.seq += 1;
        self.settled = false;
        self.seq
    }

    /// Whether a `Working` line of ask `seq` may be shown: it is the newest
    /// ask and has no answer yet.
    pub fn show_working(&self, seq: u64) -> bool {
        seq == self.seq && !self.settled
    }

    /// Ask `seq` ended: its card, or `None` when a newer ask started since
    /// (or it already ended). What it says is noted either way.
    pub fn finish(&mut self, seq: u64, r: Result<Response, AgentDown>) -> Option<AgentCard> {
        self.note_change(&r);
        if seq != self.seq || self.settled {
            // Never shown, so its question (if any) is never on the dock.
            return None;
        }
        self.settled = true;
        Some(self.settle(r))
    }

    /// Ask `seq` ended, in a conversation (the home), where every ask's
    /// answer is shown: its card, even when a newer ask started since, so a
    /// later question never makes an earlier one's answer, approval or Undo
    /// disappear. Only the newest ask's end stops its `Working` lines.
    pub fn finish_kept(&mut self, seq: u64, r: Result<Response, AgentDown>) -> AgentCard {
        if seq == self.seq {
            self.settled = true;
        }
        self.settle(r)
    }

    fn note_change(&mut self, r: &Result<Response, AgentDown>) {
        if let Ok(Response::Done {
            change_id: Some(c), ..
        }) = r
        {
            self.latest_change = Some(*c);
        }
    }

    /// The card for an undo's answer (or an ask's), noting a change it
    /// made (the latest one) or a new question it asks (now on the dock,
    /// in front).
    pub fn settle(&mut self, r: Result<Response, AgentDown>) -> AgentCard {
        self.settle_as(CardOrigin::Ask, r)
    }

    /// The card for the answer to approve (or decline) of approval `id`:
    /// it takes that card's place, so a new question it asks is shown
    /// where that one was.
    pub fn settle_answer(&mut self, id: Uuid, r: Result<Response, AgentDown>) -> AgentCard {
        let origin = self.offered.get(&id).copied().unwrap_or(CardOrigin::Ask);
        self.settle_as(origin, r)
    }

    fn settle_as(&mut self, origin: CardOrigin, r: Result<Response, AgentDown>) -> AgentCard {
        self.note_change(&r);
        let mut card = card_for(r);
        if let AgentCard::NeedsApproval {
            id,
            always_label,
            decline_label,
            ..
        } = &mut card
            && let Some((_, a, d)) = self.always.iter().find(|(i, _, _)| i == id)
        {
            *always_label = Some(a.clone());
            *decline_label = Some(d.clone());
        }
        if let AgentCard::NeedsApproval { id, picture, .. } = &mut card
            && let Some(at) = self.pictures.iter().position(|(i, _)| i == id)
        {
            // The card keeps it from here (a dock made again gets it too).
            *picture = Some(self.pictures.remove(at).1);
        }
        if let AgentCard::NeedsApproval { id, .. } = &card
            && self.offered.insert(*id, origin).is_none()
            && !self.answered.contains(id)
        {
            self.unanswered.push((origin, card.clone()));
            if self.unanswered.len() > MAX_UNANSWERED {
                self.unanswered.remove(0);
            }
        }
        card
    }

    fn answer(&mut self, id: Uuid) -> Result<(), &'static str> {
        if !self.offered.contains_key(&id) {
            return Err(NOT_OFFERED);
        }
        if !self.answered.insert(id) {
            return Err(ALREADY_ANSWERED);
        }
        self.unanswered
            .retain(|(_, c)| !matches!(c, AgentCard::NeedsApproval { id: i, .. } if *i == id));
        Ok(())
    }

    /// How many approvals wait for an answer (the menu bar's mark when the
    /// home is covered).
    pub fn waiting(&self) -> usize {
        self.unanswered.len()
    }

    /// What a new dock page is given so that no question waiting for an
    /// answer is lost: the approvals not answered yet, in the order they
    /// came. The newest one of the dock's own (an answer to its ask) comes
    /// first, in front (`AgentCard`); every other one is queued behind it,
    /// as it was ( `AgentCardPushed` for agentd's own, `AgentCardQueued`
    /// for the rest). The page arms each card's buttons again, so nothing
    /// is approved by a click meant for the page before.
    pub fn replay(&self) -> Vec<Event> {
        let front = self
            .unanswered
            .iter()
            .rposition(|(o, _)| *o == CardOrigin::Ask);
        let mut out = Vec::with_capacity(self.unanswered.len());
        if let Some(i) = front {
            out.push(Event::AgentCard(self.unanswered[i].1.clone()));
        }
        for (i, (origin, card)) in self.unanswered.iter().enumerate() {
            if Some(i) == front {
                continue;
            }
            out.push(match origin {
                CardOrigin::Pushed => Event::AgentCardPushed(card.clone()),
                CardOrigin::Ask | CardOrigin::Chat => Event::AgentCardQueued(card.clone()),
            });
        }
        out
    }

    /// Approve approval `id`: allowed once per id, ever (a double-click,
    /// Enter twice, Approve then Not now), and only for one on the dock.
    pub fn approve(&mut self, id: Uuid) -> Result<(), &'static str> {
        self.answer(id)
    }

    /// "Always" for approval `id`: only for a question that offers it
    /// (agentd said so with `PapAsk`), and once per id, as Approve.
    pub fn approve_always(&mut self, id: Uuid) -> Result<(), &'static str> {
        if !self.always.iter().any(|(i, _, _)| *i == id) {
            return Err(NO_ALWAYS);
        }
        self.answer(id)
    }

    /// Decline approval `id` (Not now, Esc): as for [`approve`](Self::approve).
    pub fn decline(&mut self, id: Uuid) -> Result<(), &'static str> {
        self.answer(id)
    }

    /// Undo `change_id`: allowed once per change, ever. `Ok` says whether
    /// the change is still the latest one reported (for an agentd too old
    /// to undo by id).
    pub fn undo(&mut self, change_id: Uuid) -> Result<bool, &'static str> {
        if !self.undone.insert(change_id) {
            return Err(ALREADY_UNDONE);
        }
        Ok(self.latest_change == Some(change_id))
    }

    /// The answer to an ask from the command bar's AI chat: the card for
    /// the chat, and the card to queue on the dock when it asks first
    /// (approvals are answered on the dock only). It goes through the
    /// queue, like agentd's own cards, never in front of or in place of the
    /// dock's own card, and never touches the dock's asks' sequence: an ask
    /// running on the dock still shows its answer, and an older one never
    /// does. What it says is noted (the latest change; the approval offered).
    pub fn chat(&mut self, r: Result<Response, AgentDown>) -> ChatAnswer {
        let reply = self.settle_as(CardOrigin::Chat, r);
        let queue = matches!(reply, AgentCard::NeedsApproval { .. }).then(|| reply.clone());
        ChatAnswer { reply, queue }
    }

    /// What agentd's event stream means for the dock: a card of agentd's
    /// own to queue (a pushed approval; safe mode or an agentd too old,
    /// each said once when it starts), or `None`. `Changed` events keep the
    /// latest change. Never touches the asks' sequence.
    pub fn on_signal(&mut self, s: &AgentSignal) -> Option<AgentCard> {
        match s {
            AgentSignal::Up(info) => {
                self.too_old = false;
                let was = std::mem::replace(&mut self.safe_mode, info.safe_mode.clone());
                match (&info.safe_mode, was) {
                    (Some(msg), None) => Some(AgentCard::AssistantOff {
                        safe_mode: Some(card_text(msg, MAX_CARD_MESSAGE)),
                    }),
                    _ => None,
                }
            }
            // Its questions went with it: none can be answered any more, so
            // none waits (the menu bar's mark) or is given to a dock again.
            AgentSignal::Down => {
                self.unanswered.clear();
                None
            }
            AgentSignal::TooOld => {
                if std::mem::replace(&mut self.too_old, true) {
                    None
                } else {
                    Some(AgentCard::AssistantTooOld)
                }
            }
            AgentSignal::Event(Response::Changed {
                change_id: Some(c), ..
            }) => {
                self.latest_change = Some(*c);
                None
            }
            // The next question takes "Always" too (an app's first use).
            AgentSignal::Event(Response::PapAsk {
                id,
                always_label,
                decline_label,
            }) => {
                self.always.push((
                    *id,
                    plain_text(always_label, MAX_APPROVE_LABEL),
                    plain_text(decline_label, MAX_APPROVE_LABEL),
                ));
                if self.always.len() > MAX_UNANSWERED {
                    self.always.remove(0);
                }
                None
            }
            // A question closed (answered anywhere, expired, or its session
            // ended): its picture is dropped, and its card is never handed
            // to a dock made again (Task 36).
            AgentSignal::Event(Response::QuestionClosed { id, .. }) => {
                self.pictures.retain(|(i, _)| i != id);
                self.unanswered.retain(
                    |(_, c)| !matches!(c, AgentCard::NeedsApproval { id: i, .. } if i == id),
                );
                None
            }
            // The next question shows what it would press (a risky screen step).
            AgentSignal::Event(Response::QuestionPicture { id, png_base64 }) => {
                if card_picture_ok(png_base64) {
                    self.pictures.push((*id, png_base64.clone()));
                    if self.pictures.len() > MAX_UNANSWERED {
                        self.pictures.remove(0);
                    }
                }
                None
            }
            AgentSignal::Event(r @ Response::NeedsApproval { .. }) => {
                Some(self.settle_as(CardOrigin::Pushed, Ok(r.clone())))
            }
            AgentSignal::Event(_) => None,
        }
    }
}
