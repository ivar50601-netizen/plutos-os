//! Mail's backend (slice 1 of SPEC-0034): IMAP and SMTP accounts that sign
//! in with an app password, their folders, the newest mails of a folder,
//! one mail read with pictures from the internet blocked, and sending.
//!
//! - The app password is typed in the host's own field
//!   ([`plutos_app::AppCtx::ask_secret`]), never in the page, and kept only in
//!   the keyring ([`secrets`]). The rest of an account is in
//!   `<data>/pikko/mail/accounts.json` ([`accounts`]).
//! - The network work runs on the engine's own thread ([`engine`]), always
//!   over TLS.
//! - A mail's HTML is cleaned here ([`message`]): no scripts, styles, forms
//!   or frames, and no picture keeps an address. Links become numbers; only
//!   `mail_open_link` opens one, in the browser, after the page has shown
//!   its real address.
//! - Sending is the person's: the page asks "Send this mail?" first, and the
//!   assistant pressing Send through PAP is a send by its words (ADR-0044).
//!   There is no call that moves, archives or deletes mail in this slice.

pub mod accounts;
pub mod engine;
pub mod message;
pub mod secrets;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use lettre::message::header::ContentType;
use lettre::message::{Mailbox, Mailboxes};
use plutos_app::{App, AppCtx, Call, SecretAsk};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

pub use crate::accounts::{Accounts, MailAccount, MailAccountSpec};
use crate::engine::{Engine, Fail, Role, Security};
pub use crate::message::{MailAttachment, MailMessage, MailSummary};
use crate::secrets::{SecretStore, key_for};

/// A mail the person wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailDraft {
    /// Addresses, one a person.
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
    /// Plain text.
    pub body: String,
    /// The Message-ID of the mail this answers, if it is a reply.
    pub in_reply_to: Option<String>,
}

/// What Mail's page may ask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "call",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[ts(export, export_to = "../../ui/gen/")]
pub enum MailCall {
    /// The accounts (a [`MailAccountsReply`]).
    MailAccounts,
    /// Asks for the app password in the host's own field, checks it with the
    /// IMAP server, then keeps the password in the keyring and the rest in
    /// Mail's folder (a [`MailAccountAddReply`]).
    MailAccountAdd { account: MailAccountSpec },
    /// Asks for an account's app password again (after the provider turned
    /// the old one off), checks it and keeps it.
    MailAccountPassword { account: String },
    /// Forgets an account and deletes its app password from the keyring.
    /// The page asks the person first.
    MailAccountRemove { account: String },
    /// An account's folders (a [`MailFoldersReply`]).
    MailFolders { account: String },
    /// A folder's newest mails (a [`MailListReply`]).
    MailList { account: String, folder: String },
    /// One mail (a [`MailMessage`]); it is marked read.
    MailRead {
        account: String,
        folder: String,
        uid: u32,
    },
    /// Opens link `link` of the mail this window read last, in the browser.
    MailOpenLink { link: u32 },
    /// Sends a mail the person wrote and said yes to (a [`MailSendReply`]).
    MailSend { account: String, draft: MailDraft },
}

const MAX_ID: usize = 254;
const MAX_FOLDER: usize = 1000;
const MAX_PEOPLE: usize = 50;
const MAX_SUBJECT: usize = 998;
const MAX_BODY: usize = 1_000_000;

impl Call for MailCall {
    fn namespace(&self) -> &'static str {
        "mail"
    }

    fn check(&self) -> Result<(), String> {
        let short = |s: &str, max: usize, what: &str| {
            if s.len() > max {
                Err(format!("{what} too long"))
            } else {
                Ok(())
            }
        };
        match self {
            MailCall::MailAccounts | MailCall::MailOpenLink { .. } => Ok(()),
            MailCall::MailAccountAdd { account } => {
                for (s, w) in [
                    (&account.name, "name"),
                    (&account.address, "address"),
                    (&account.imap_host, "imap_host"),
                    (&account.smtp_host, "smtp_host"),
                    (&account.user, "user"),
                ] {
                    short(s, 400, w)?;
                }
                Ok(())
            }
            MailCall::MailAccountPassword { account }
            | MailCall::MailAccountRemove { account }
            | MailCall::MailFolders { account } => short(account, MAX_ID, "account"),
            MailCall::MailList { account, folder }
            | MailCall::MailRead {
                account, folder, ..
            } => {
                short(account, MAX_ID, "account")?;
                short(folder, MAX_FOLDER, "folder")
            }
            MailCall::MailSend { account, draft } => {
                short(account, MAX_ID, "account")?;
                if draft.to.len() + draft.cc.len() > MAX_PEOPLE {
                    return Err("too many people".into());
                }
                for p in draft.to.iter().chain(&draft.cc) {
                    short(p, MAX_ID, "address")?;
                }
                short(&draft.subject, MAX_SUBJECT, "subject")?;
                short(&draft.body, MAX_BODY, "body")?;
                short(
                    draft.in_reply_to.as_deref().unwrap_or(""),
                    MAX_SUBJECT,
                    "in_reply_to",
                )
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailAccountsReply {
    pub accounts: Vec<MailAccount>,
}

/// `account` is null when the person pressed Cancel: nothing was saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailAccountAddReply {
    pub account: Option<MailAccount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailFolder {
    /// Its name on the server; the page hands it back as it is.
    pub id: String,
    /// Its name for the person.
    pub name: String,
    /// inbox, sent, drafts, archive, junk, trash or other.
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailFoldersReply {
    pub folders: Vec<MailFolder>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailListReply {
    /// How many mails the folder holds.
    pub total: u32,
    /// The newest, newest first.
    pub messages: Vec<MailSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailSendReply {
    /// Whether a copy was put in the account's Sent folder.
    pub kept_copy: bool,
}

const NO_ACCOUNT: &str = "Mail doesn't know that account any more.";
const NO_PASSWORD: &str = "Mail has no app password for this account. Type it again.";
const BUSY: &str = "The password box is already open.";

/// Opens an address in the browser; an error is words for the person.
type Opener = Box<dyn Fn(&str) -> Pin<Box<dyn Future<Output = Result<(), String>>>>>;

/// Mail's backend.
pub struct Mail {
    accounts: Accounts,
    secrets: Arc<dyn SecretStore>,
    security: Security,
    engine: Engine,
    open: Opener,
    /// The links of the mail each window read last, by window.
    links: RefCell<HashMap<u32, Vec<String>>>,
    asking: Cell<bool>,
}

/// The app password, zeroed when dropped.
struct Pass(String);

impl Drop for Pass {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        for b in bytes.iter_mut() {
            // Volatile, so the writes are not optimised away.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
    }
}

/// A job on the engine's thread.
type Job<T> = Pin<Box<dyn Future<Output = Result<T, Fail>>>>;

impl Mail {
    /// `dir`: Mail's own folder; `secrets`: where app passwords go;
    /// `open`: opens an address in the browser.
    pub fn new<F>(
        dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
        security: Security,
        open: impl Fn(String) -> F + 'static,
    ) -> Mail
    where
        F: Future<Output = Result<(), String>> + 'static,
    {
        Mail {
            accounts: Accounts::new(dir),
            secrets,
            security,
            engine: Engine::start(),
            open: Box::new(move |a| Box::pin(open(a.to_owned()))),
            links: RefCell::new(HashMap::new()),
            asking: Cell::new(false),
        }
    }

    fn account(&self, id: &str) -> Result<MailAccountSpec, String> {
        self.accounts.find(id).ok_or_else(|| NO_ACCOUNT.to_owned())
    }

    /// Runs `job` on the engine with the account's app password, read from
    /// the keyring there.
    async fn with_password<T: Send + 'static>(
        &self,
        spec: MailAccountSpec,
        job: impl FnOnce(MailAccountSpec, Pass, Security) -> Job<T> + Send + 'static,
    ) -> Result<T, String> {
        let secrets = Arc::clone(&self.secrets);
        let security = self.security;
        self.engine
            .run(move |rt| {
                let pass = Pass(secrets.get(&key_for(&spec.id())).ok_or(NO_PASSWORD)?);
                rt.block_on(job(spec, pass, security))
                    .map_err(|f| f.words())
            })
            .await?
    }

    /// Asks for the app password, checks it with the server, keeps it.
    async fn ask_and_keep(&self, spec: MailAccountSpec, ctx: &AppCtx) -> Result<Value, String> {
        if self.asking.replace(true) {
            return Err(BUSY.to_owned());
        }
        let typed = ctx
            .ask_secret(SecretAsk {
                title: format!("App password for {}", spec.address),
                field_label: "App password".to_owned(),
                accept: "Save".to_owned(),
            })
            .await;
        self.asking.set(false);
        let Some(typed) = typed else {
            return reply(&MailAccountAddReply { account: None });
        };
        let pass = Pass(typed.expose().to_owned());
        drop(typed);
        let secrets = Arc::clone(&self.secrets);
        let security = self.security;
        let checked = spec.clone();
        self.engine
            .run(move |rt| {
                rt.block_on(engine::check(&checked, &pass.0, security))
                    .map_err(|f| f.words())?;
                secrets.set(&key_for(&checked.id()), &pass.0)
            })
            .await??;
        if let Err(e) = self.accounts.put(&spec) {
            let _ = self.secrets.delete(&key_for(&spec.id()));
            return Err(e);
        }
        reply(&MailAccountAddReply {
            account: Some(spec.view()),
        })
    }

    fn build(spec: &MailAccountSpec, draft: &MailDraft) -> Result<lettre::Message, String> {
        let bad = |a: &str| format!("\u{201C}{a}\u{201D} isn't an email address.");
        let parse = |list: &[String]| -> Result<Vec<Mailbox>, String> {
            list.iter()
                .map(|a| a.trim())
                .filter(|a| !a.is_empty())
                .map(|a| a.parse::<Mailbox>().map_err(|_| bad(a)))
                .collect()
        };
        let to = parse(&draft.to)?;
        let cc = parse(&draft.cc)?;
        if to.is_empty() && cc.is_empty() {
            return Err("Who is this mail to? Type an address in To.".to_owned());
        }
        let from = Mailbox::new(
            Some(spec.name.clone()),
            spec.address.parse().map_err(|_| bad(&spec.address))?,
        );
        let mut b = lettre::Message::builder()
            .from(from)
            .subject(message::clean_line(&draft.subject, MAX_SUBJECT));
        if !to.is_empty() {
            b = b.mailbox(lettre::message::header::To::from(Mailboxes::from_iter(to)));
        }
        if !cc.is_empty() {
            b = b.mailbox(lettre::message::header::Cc::from(Mailboxes::from_iter(cc)));
        }
        if let Some(id) = draft
            .in_reply_to
            .as_deref()
            .filter(|i| !i.trim().is_empty())
        {
            let id = format!(
                "<{}>",
                id.trim().trim_start_matches('<').trim_end_matches('>')
            );
            b = b.in_reply_to(id.clone()).references(id);
        }
        b.header(ContentType::TEXT_PLAIN)
            .body(draft.body.replace("\r\n", "\n"))
            .map_err(|_| "Mail couldn't put this mail together.".to_owned())
    }

    async fn send(&self, id: String, draft: MailDraft) -> Result<Value, String> {
        let spec = self.account(&id)?;
        let message = Self::build(&spec, &draft)?;
        let raw = message.formatted();
        self.with_password(spec.clone(), move |s, p, sec| {
            Box::pin(async move { engine::send(&s, &p.0, sec, message).await })
        })
        .await?;
        // A copy in Sent, where the account has one; sent either way.
        let kept_copy = self
            .with_password(spec, move |s, p, sec| {
                Box::pin(async move {
                    let folders = engine::folders(&s, &p.0, sec).await?;
                    let Some(sent) = folders.into_iter().find(|f| f.role == Role::Sent) else {
                        return Ok(false);
                    };
                    engine::keep_copy(&s, &p.0, sec, &sent.id, &raw).await?;
                    Ok(true)
                })
            })
            .await
            .unwrap_or(false);
        reply(&MailSendReply { kept_copy })
    }
}

fn reply<T: Serialize>(v: &T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|_| "Mail couldn't answer that.".to_owned())
}

impl App for Mail {
    type Call = MailCall;

    async fn handle(&self, call: MailCall, ctx: &AppCtx) -> Result<Value, String> {
        match call {
            MailCall::MailAccounts => reply(&MailAccountsReply {
                accounts: self
                    .accounts
                    .all()
                    .iter()
                    .map(MailAccountSpec::view)
                    .collect(),
            }),
            MailCall::MailAccountAdd { account } => {
                if let Some(p) = account.problem() {
                    return Err(p.to_owned());
                }
                self.ask_and_keep(account, ctx).await
            }
            MailCall::MailAccountPassword { account } => {
                let spec = self.account(&account)?;
                self.ask_and_keep(spec, ctx).await
            }
            MailCall::MailAccountRemove { account } => {
                let spec = self.account(&account)?;
                let secrets = Arc::clone(&self.secrets);
                let key = key_for(&spec.id());
                self.engine.run(move |_| secrets.delete(&key)).await??;
                self.accounts.remove(&spec.id())?;
                Ok(Value::Null)
            }
            MailCall::MailFolders { account } => {
                let spec = self.account(&account)?;
                let folders = self
                    .with_password(spec, |s, p, sec| {
                        Box::pin(async move { engine::folders(&s, &p.0, sec).await })
                    })
                    .await?;
                reply(&MailFoldersReply {
                    folders: folders
                        .into_iter()
                        .map(|f| MailFolder {
                            id: f.id,
                            name: f.name,
                            role: f.role.word().to_owned(),
                        })
                        .collect(),
                })
            }
            MailCall::MailList { account, folder } => {
                let spec = self.account(&account)?;
                let (total, messages) = self
                    .with_password(spec, move |s, p, sec| {
                        Box::pin(async move { engine::list(&s, &p.0, sec, &folder).await })
                    })
                    .await?;
                reply(&MailListReply { total, messages })
            }
            MailCall::MailRead {
                account,
                folder,
                uid,
            } => {
                let spec = self.account(&account)?;
                let m = self
                    .with_password(spec, move |s, p, sec| {
                        Box::pin(async move { engine::read(&s, &p.0, sec, &folder, uid).await })
                    })
                    .await?;
                self.links
                    .borrow_mut()
                    .insert(ctx.win_id(), m.links.clone());
                reply(&m)
            }
            MailCall::MailOpenLink { link } => {
                let address = self
                    .links
                    .borrow()
                    .get(&ctx.win_id())
                    .and_then(|l| l.get(link as usize).cloned())
                    .ok_or_else(|| "That link isn't in the mail that is open.".to_owned())?;
                (self.open)(&address).await.map(|()| Value::Null)
            }
            MailCall::MailSend { account, draft } => self.send(account, draft).await,
        }
    }
}

/// Mail's own folder: `$XDG_DATA_HOME/pikko/mail`, else
/// `~/.local/share/pikko/mail`.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share")
        });
    base.join("pikko/mail")
}

/// Mail as the app host runs it: the keyring, TLS, and links opened in the
/// browser through GIO.
#[cfg(feature = "host")]
pub fn new() -> impl App {
    // The rig's practice server has no TLS; test builds only.
    let plain = cfg!(feature = "test-hooks")
        && std::env::var_os("PIKKO_TEST_MAIL_PLAIN").is_some_and(|v| v == "1");
    Mail::new(
        data_dir(),
        Arc::new(secrets::KeyringStore),
        if plain {
            Security::PlainLoopback
        } else {
            Security::Tls
        },
        host::open_in_browser,
    )
}

#[cfg(feature = "host")]
mod host {
    const CANT_OPEN: &str = "I couldn't open that link.";

    pub(crate) async fn open_in_browser(address: String) -> Result<(), String> {
        gio::AppInfo::launch_default_for_uri_future(&address, None::<&gio::AppLaunchContext>)
            .await
            .map_err(|_| CANT_OPEN.to_owned())
    }
}
