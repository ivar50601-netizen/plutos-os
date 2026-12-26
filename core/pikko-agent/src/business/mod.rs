//! Setting Plutos up for a business (SPEC-0037, ADR-0054), slice 1.
//!
//! 1. "Set up Plutos for my business" gets the website question.
//! 2. An address gets a question of its own: read up to 5 public pages of
//!    that site? Nothing is fetched before that yes, and nothing at all with
//!    "This device only" on.
//! 3. The pages are read as text ([`site`]); the kit is picked from our own
//!    files by its words ([`kit`]) and the business's details are found by
//!    fixed rules ([`details`]). No model sees the pages.
//! 4. The kit card (`docs.starter_kit`) lists what was found, where, and
//!    each template; its yes makes them in Documents as one undoable change.
//!
//! "Skip" (no website) gives the kit for the kind of business the person
//! named, with the templates' blanks left in.

pub mod details;
pub mod fill;
pub mod html;
pub mod kit;
pub mod site;
pub mod tool;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::json;
use uuid::Uuid;

use crate::executor::Submit;
use crate::ipc::{Response, Where};
use crate::service::Service;
use crate::tool::{Outcome, ToolCall};
use details::{Details, find_details};
use kit::{Kit, match_kit};
use site::{Fetcher, MAX_PAGES, Site, parse_site, read_site};

/// How long the website question, and a question to read, stay open.
const OPEN_FOR: Duration = Duration::from_secs(10 * 60);
/// The most read questions open at once.
const MAX_OPEN_READS: usize = 4;

pub const ASK_SITE: &str = "What's your business's website? I'll read up to 5 of its public pages to suggest a starter kit. You can skip this: just say \"skip\".";
pub const KINDS: &str = "Starter kits so far are for tutoring and freelance work: say \"set up Plutos for my tutoring\" or \"set up Plutos for my freelance work\".";
pub const DEVICE_ONLY: &str = "\"This device only\" is on, so I won't fetch your website.";

struct OpenRead {
    site: Site,
    kit: Option<&'static Kit>,
    asked: Instant,
}

#[derive(Default)]
struct State {
    /// The website question is open, with the kit the person's words named.
    awaiting: Option<(Option<&'static Kit>, Instant)>,
    reads: HashMap<Uuid, OpenRead>,
}

/// The setup flow's open questions, and how it reads sites.
pub struct BusinessSetup {
    fetcher: Arc<dyn Fetcher>,
    state: Mutex<State>,
}

impl BusinessSetup {
    pub fn new(fetcher: Arc<dyn Fetcher>) -> Self {
        BusinessSetup {
            fetcher,
            state: Mutex::new(State::default()),
        }
    }

    fn await_site(&self, kit: Option<&'static Kit>) {
        self.state.lock().unwrap().awaiting = Some((kit, Instant::now()));
    }

    /// The open website question, if any; it is closed either way.
    fn take_awaiting(&self) -> Option<Option<&'static Kit>> {
        let (kit, asked) = self.state.lock().unwrap().awaiting.take()?;
        (asked.elapsed() < OPEN_FOR).then_some(kit)
    }

    fn add_read(&self, site: Site, kit: Option<&'static Kit>) -> Uuid {
        let mut s = self.state.lock().unwrap();
        s.reads.retain(|_, r| r.asked.elapsed() < OPEN_FOR);
        while s.reads.len() >= MAX_OPEN_READS {
            let oldest = s
                .reads
                .iter()
                .min_by_key(|(_, r)| r.asked)
                .map(|(id, _)| *id);
            match oldest {
                Some(id) => s.reads.remove(&id),
                None => break,
            };
        }
        let id = Uuid::new_v4();
        s.reads.insert(
            id,
            OpenRead {
                site,
                kit,
                asked: Instant::now(),
            },
        );
        id
    }

    fn take_read(&self, id: Uuid) -> Option<OpenRead> {
        let r = self.state.lock().unwrap().reads.remove(&id)?;
        (r.asked.elapsed() < OPEN_FOR).then_some(r)
    }
}

struct Res {
    start: Regex,
    skip: Regex,
    domain: Regex,
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    R.get_or_init(|| Res {
        start: Regex::new(
            r"(?i)^(?:please\s+)?(?:(?:can|could|would)\s+you\s+)?set\s+(?:up\s+)?(?:plutos|pikko|this\s+computer|my\s+computer|me|it|things|everything)(?:\s+up)?\s+for\s+(?:my|our)\s+(?P<what>[^,:]{1,60}?)(?:(?:\s*[,:]\s*|\s+-\s+|\s+at\s+|\s+with\s+)(?P<site>\S+))?\s*(?:,?\s*please)?[.!?]?$",
        )
        .unwrap(),
        skip: Regex::new(
            r"(?i)^(?:skip(?:\s+(?:it|this|that))?|no(?:pe)?|none|no\s+(?:web)?site|i\s+don'?t\s+have\s+(?:one|a\s+(?:web)?site))[.!]?$",
        )
        .unwrap(),
        domain: Regex::new(r"(?i)^(?:[a-z0-9-]{1,63}\.)+[a-z]{2,63}\.?(?:/\S*)?$").unwrap(),
    })
}

/// A bare website address, as a reply to the website question.
fn looks_like_site(t: &str) -> bool {
    !t.contains(char::is_whitespace)
        && (t.contains("://") || res().domain.is_match(t) || t.parse::<std::net::IpAddr>().is_ok())
}

fn done(message: impl Into<String>) -> Response {
    Response::Done {
        message: message.into(),
        place: Some(Where::Device),
        change_id: None,
        result: None,
    }
}

fn refused(message: impl Into<String>) -> Response {
    Response::Refused {
        message: message.into(),
        place: Some(Where::Device),
    }
}

fn tell_kind() -> String {
    format!("You can tell me what kind of business it is instead. {KINDS}")
}

impl Service {
    /// Sets up the business starter kit's flow (see [`BusinessSetup`]).
    pub fn with_business(mut self, setup: Arc<BusinessSetup>) -> Service {
        self.business = Some(setup);
        self
    }

    /// The answer when `text` is part of the business setup; `None` lets
    /// the ask go on as usual.
    pub(crate) async fn business_ask(&self, text: &str) -> Option<Response> {
        let b = self.business.as_ref()?;
        let t = text.trim();
        if let Some(c) = res().start.captures(t) {
            let kit = c.name("what").and_then(|w| match_kit(w.as_str(), 1));
            return Some(match c.name("site") {
                Some(s) => {
                    b.take_awaiting();
                    self.business_site(b, s.as_str(), kit)
                }
                None => {
                    b.await_site(kit);
                    done(ASK_SITE)
                }
            });
        }
        let kit = b.take_awaiting()?;
        if res().skip.is_match(t) {
            return Some(match kit {
                Some(kit) => {
                    self.business_offer(kit, None, Details::default(), false)
                        .await
                }
                None => done(format!(
                    "Okay. Tell me what kind of business it is. {KINDS}"
                )),
            });
        }
        looks_like_site(t).then(|| self.business_site(b, t, kit))
    }

    /// The question before reading `input`'s site.
    fn business_site(&self, b: &BusinessSetup, input: &str, kit: Option<&'static Kit>) -> Response {
        if self.chooser.is_device_only() {
            return refused(format!("{DEVICE_ONLY} {}", tell_kind()));
        }
        let site = match parse_site(input) {
            Ok(s) => s,
            Err(e) => return refused(format!("{e} {}", tell_kind())),
        };
        let summary = format!("Read up to {MAX_PAGES} public pages of {}?", site.host());
        let id = b.add_read(site, kit);
        Response::NeedsApproval {
            id,
            summary,
            details: vec![
                "Only this site: no sign-in, and nothing about you is sent.".into(),
                "Nothing is set up until you say yes to the kit.".into(),
            ],
            not_run: vec![],
            approve_label: Some("Read it".into()),
            place: Some(Where::Device),
        }
    }

    /// The answer to Read it: the site is read and the kit card offered.
    /// `None` when `id` isn't one of the setup's questions.
    pub(crate) async fn business_approve(&self, id: Uuid) -> Option<Response> {
        let b = self.business.as_ref()?;
        let read = b.take_read(id)?;
        // Checked again: the switch may have changed since the question.
        if self.chooser.is_device_only() {
            return Some(refused(format!("{DEVICE_ONLY} {}", tell_kind())));
        }
        let host = read.site.host().to_string();
        let pages = match read_site(b.fetcher.as_ref(), &read.site).await {
            Ok(p) => p,
            Err(e) => {
                return Some(refused(format!(
                    "I couldn't read {host}. {e} {}",
                    tell_kind()
                )));
            }
        };
        let words: String = pages.iter().flat_map(|p| [p.text.as_str(), "\n"]).collect();
        if words.trim().is_empty() {
            return Some(refused(format!(
                "I couldn't find any words on {host}: it may only show them with scripts. {}",
                tell_kind()
            )));
        }
        let Some(kit) = read.kit.or_else(|| match_kit(&words, 2)) else {
            let n = pages.len();
            let pages_word = if n == 1 { "page" } else { "pages" };
            return Some(done(format!(
                "I read {n} {pages_word} of {host}, but I couldn't tell which starter kit fits. {KINDS}"
            )));
        };
        let details = find_details(&pages);
        Some(self.business_offer(kit, Some(host), details, true).await)
    }

    /// True when `id` was one of the setup's questions (it is dropped).
    pub(crate) fn business_decline(&self, id: Uuid) -> bool {
        self.business
            .as_ref()
            .is_some_and(|b| b.take_read(id).is_some())
    }

    /// The kit card. After a site was read it is submitted as following
    /// outside text, so it asks even if its tier were lowered.
    async fn business_offer(
        &self,
        kit: &'static Kit,
        site: Option<String>,
        details: Details,
        read_outside: bool,
    ) -> Response {
        let call = ToolCall {
            tool: tool::STARTER_KIT.into(),
            args: json!({"kit": kit.id, "site": site, "details": details}),
        };
        match self.executor.submit(call, read_outside).await {
            Submit::NeedsApproval { id, plan } => Response::NeedsApproval {
                id,
                summary: plan.summary,
                details: plan.details,
                not_run: vec![],
                approve_label: plan.approve_label,
                place: Some(Where::Device),
            },
            Submit::Done {
                outcome: Outcome::Done { message, result },
                change_id,
            } => Response::Done {
                message,
                place: Some(Where::Device),
                change_id,
                result,
            },
            Submit::Done {
                outcome: Outcome::Refused { message },
                ..
            }
            | Submit::Refused(message) => refused(message),
        }
    }
}
