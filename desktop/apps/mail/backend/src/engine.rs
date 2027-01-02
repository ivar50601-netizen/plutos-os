//! The mail engine: IMAP (async-imap) and SMTP (lettre) on a thread of its
//! own with a small tokio runtime, so the app host's GLib loop never waits
//! on the network. Each job opens its own connection and logs out after it.
//!
//! TLS is always on, with the Mozilla roots (webpki-roots): IMAP on its
//! own TLS port, SMTP on 465 with TLS from the start and otherwise with
//! STARTTLS required. Only [`Security::PlainLoopback`], which the host never
//! picks outside the test rig, talks without TLS, and then only to
//! 127.0.0.1.

use std::fmt;
use std::pin::Pin;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::TryStreamExt;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio::time::timeout;

use crate::accounts::MailAccountSpec;
use crate::message::{self, MailMessage, MailSummary, decode_folder_name};

/// How Mail talks to servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// TLS, always (the only choice outside the test rig).
    Tls,
    /// No TLS, to 127.0.0.1 only: the practice server in the tests.
    PlainLoopback,
}

/// Why a job failed. [`Fail::words`] says it for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// The server refused the user name or app password.
    SignIn(String),
    /// No connection to the server.
    Reach(String),
    /// The server's certificate couldn't be checked.
    Certificate(String),
    /// Anything else, in words already.
    Other(String),
}

impl Fail {
    pub fn words(&self) -> String {
        match self {
            Fail::SignIn(h) => format!("{h} didn't accept the user name or app password."),
            Fail::Reach(h) => format!("Can't reach {h}."),
            Fail::Certificate(h) => {
                format!("{h}'s certificate couldn't be checked, so Mail didn't connect.")
            }
            Fail::Other(w) => w.clone(),
        }
    }
}

const WAIT: Duration = Duration::from_secs(30);
/// The largest mail Mail opens.
pub const MAX_MAIL_BYTES: u32 = 25 * 1024 * 1024;
/// The newest this many mails of a folder are listed.
pub const LIST_SIZE: u32 = 50;

type Job = Box<dyn FnOnce(&Runtime) + Send>;

/// The engine's thread. Jobs run one at a time, in order.
pub struct Engine {
    tx: Mutex<mpsc::Sender<Job>>,
}

impl Engine {
    pub fn start() -> Engine {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("pikko-mail".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                while let Ok(job) = rx.recv() {
                    job(&rt);
                }
            })
            .expect("the mail thread starts");
        Engine { tx: Mutex::new(tx) }
    }

    /// Runs `f` on the engine's thread. Keyring calls go in `f` outside
    /// `rt.block_on`; network work inside it.
    pub fn run<T, F>(&self, f: F) -> impl Future<Output = Result<T, String>> + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce(&Runtime) -> T + Send + 'static,
    {
        let (done, answer) = futures_channel::oneshot::channel();
        let sent = self.tx.lock().unwrap().send(Box::new(move |rt| {
            let _ = done.send(f(rt));
        }));
        async move {
            sent.map_err(|_| STOPPED.to_owned())?;
            answer.await.map_err(|_| STOPPED.to_owned())
        }
    }
}

const STOPPED: &str = "Mail's connection stopped. Close Mail and open it again.";

/// A connection, with or without TLS.
enum Conn {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl fmt::Debug for Conn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Conn::Plain(_) => "Conn::Plain",
            Conn::Tls(_) => "Conn::Tls",
        })
    }
}

impl AsyncRead for Conn {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Conn::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Conn::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Conn {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Conn::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Conn::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Conn::Plain(s) => Pin::new(s).poll_flush(cx),
            Conn::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Conn::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Conn::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

type Session = async_imap::Session<Conn>;

fn tls_config() -> Result<Arc<rustls::ClientConfig>, rustls::Error> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // ring, as lettre's TLS and the rest of the lock use it. rustls marks it
    // deprecated only because it has no post-quantum key exchange; aws-lc-rs
    // would bring a C and CMake build into every package.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ))
}

fn loopback_only(security: Security, host: &str) -> Result<(), Fail> {
    if security == Security::PlainLoopback && host != "127.0.0.1" {
        return Err(Fail::Other(
            "Without TLS, Mail only talks to 127.0.0.1.".to_owned(),
        ));
    }
    Ok(())
}

/// Connects and signs in to the account's IMAP server.
async fn imap(spec: &MailAccountSpec, pass: &str, security: Security) -> Result<Session, Fail> {
    let host = spec.imap_host.as_str();
    loopback_only(security, host)?;
    let reach = || Fail::Reach(host.to_owned());
    let tcp = timeout(WAIT, TcpStream::connect((host, spec.imap_port)))
        .await
        .map_err(|_| reach())?
        .map_err(|_| reach())?;
    let conn = match security {
        Security::PlainLoopback => Conn::Plain(tcp),
        Security::Tls => {
            let config = tls_config().map_err(|_| Fail::Certificate(host.to_owned()))?;
            let name =
                rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(|_| reach())?;
            let tls = timeout(
                WAIT,
                tokio_rustls::TlsConnector::from(config).connect(name, tcp),
            )
            .await
            .map_err(|_| reach())?
            .map_err(|e| {
                if e.get_ref()
                    .and_then(|i| i.downcast_ref::<rustls::Error>())
                    .is_some_and(|r| matches!(r, rustls::Error::InvalidCertificate(_)))
                {
                    Fail::Certificate(host.to_owned())
                } else {
                    reach()
                }
            })?;
            Conn::Tls(Box::new(tls))
        }
    };
    let mut client = async_imap::Client::new(conn);
    // The server's greeting.
    timeout(WAIT, client.read_response())
        .await
        .map_err(|_| reach())?
        .map_err(|_| reach())?
        .ok_or_else(reach)?;
    match timeout(WAIT, client.login(&spec.user, pass)).await {
        Err(_) => Err(reach()),
        Ok(Ok(session)) => Ok(session),
        Ok(Err((async_imap::error::Error::No(_), _))) => Err(Fail::SignIn(host.to_owned())),
        Ok(Err((async_imap::error::Error::Bad(_), _))) => Err(Fail::SignIn(host.to_owned())),
        Ok(Err(_)) => Err(reach()),
    }
}

/// A server's refusal or a lost connection, as a [`Fail`].
fn lost(host: &str) -> impl Fn(async_imap::error::Error) -> Fail + '_ {
    move |e| match e {
        async_imap::error::Error::No(_) | async_imap::error::Error::Bad(_) => Fail::Other(format!(
            "{host} said no to that. Try again, or check the folder still exists."
        )),
        _ => Fail::Reach(host.to_owned()),
    }
}

async fn bye(mut s: Session) {
    let _ = timeout(Duration::from_secs(5), s.logout()).await;
}

/// Signs in and out: whether the server takes this app password.
pub async fn check(spec: &MailAccountSpec, pass: &str, security: Security) -> Result<(), Fail> {
    bye(imap(spec, pass, security).await?).await;
    Ok(())
}

/// What a folder is for, from its special-use attribute (RFC 6154).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Inbox,
    Sent,
    Drafts,
    Archive,
    Junk,
    Trash,
    Other,
}

impl Role {
    pub fn word(self) -> &'static str {
        match self {
            Role::Inbox => "inbox",
            Role::Sent => "sent",
            Role::Drafts => "drafts",
            Role::Archive => "archive",
            Role::Junk => "junk",
            Role::Trash => "trash",
            Role::Other => "other",
        }
    }
    fn name(self) -> Option<&'static str> {
        Some(match self {
            Role::Inbox => "Inbox",
            Role::Sent => "Sent",
            Role::Drafts => "Drafts",
            Role::Archive => "Archive",
            Role::Junk => "Junk",
            Role::Trash => "Trash",
            Role::Other => return None,
        })
    }
}

/// A folder: its name on the server, its name for the person, its role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub role: Role,
}

/// The account's folders that hold mail: Inbox first, then Sent, Drafts,
/// Archive, Junk and Trash, then the rest by name. At most 500.
pub async fn folders(
    spec: &MailAccountSpec,
    pass: &str,
    security: Security,
) -> Result<Vec<Folder>, Fail> {
    use async_imap::types::NameAttribute as A;
    let host = spec.imap_host.as_str();
    let mut s = imap(spec, pass, security).await?;
    let names: Vec<_> = {
        let stream = timeout(WAIT, s.list(Some(""), Some("*")))
            .await
            .map_err(|_| Fail::Reach(host.to_owned()))?
            .map_err(lost(host))?;
        timeout(WAIT, stream.try_collect::<Vec<_>>())
            .await
            .map_err(|_| Fail::Reach(host.to_owned()))?
            .map_err(lost(host))?
    };
    let mut out: Vec<Folder> = names
        .iter()
        .filter(|n| !n.attributes().contains(&A::NoSelect))
        .take(500)
        .map(|n| {
            let id = n.name().to_owned();
            let role = if id.eq_ignore_ascii_case("INBOX") {
                Role::Inbox
            } else {
                n.attributes()
                    .iter()
                    .find_map(|a| match a {
                        A::Sent => Some(Role::Sent),
                        A::Drafts => Some(Role::Drafts),
                        A::Archive => Some(Role::Archive),
                        A::Junk => Some(Role::Junk),
                        A::Trash => Some(Role::Trash),
                        _ => None,
                    })
                    .unwrap_or(Role::Other)
            };
            let name = role
                .name()
                .map(str::to_owned)
                .unwrap_or_else(|| decode_folder_name(&id));
            Folder { id, name, role }
        })
        .collect();
    drop(names);
    out.sort_by(|a, b| (a.role, &a.name).cmp(&(b.role, &b.name)));
    bye(s).await;
    Ok(out)
}

fn seen(f: &async_imap::types::Fetch) -> bool {
    f.flags().any(|fl| fl == async_imap::types::Flag::Seen)
}

/// The newest [`LIST_SIZE`] mails of a folder, newest first, and how many
/// it holds. Nothing is marked read.
pub async fn list(
    spec: &MailAccountSpec,
    pass: &str,
    security: Security,
    folder: &str,
) -> Result<(u32, Vec<MailSummary>), Fail> {
    let host = spec.imap_host.as_str();
    let mut s = imap(spec, pass, security).await?;
    let mbox = timeout(WAIT, s.examine(folder))
        .await
        .map_err(|_| Fail::Reach(host.to_owned()))?
        .map_err(lost(host))?;
    let total = mbox.exists;
    if total == 0 {
        bye(s).await;
        return Ok((0, Vec::new()));
    }
    let from = total.saturating_sub(LIST_SIZE - 1).max(1);
    let mut out: Vec<(u32, MailSummary)> = {
        let stream = timeout(
            WAIT,
            s.fetch(format!("{from}:{total}"), "(UID FLAGS BODY.PEEK[HEADER])"),
        )
        .await
        .map_err(|_| Fail::Reach(host.to_owned()))?
        .map_err(lost(host))?;
        let fetched: Vec<_> = timeout(WAIT, stream.try_collect::<Vec<_>>())
            .await
            .map_err(|_| Fail::Reach(host.to_owned()))?
            .map_err(lost(host))?;
        fetched
            .iter()
            .filter_map(|f| {
                let uid = f.uid?;
                Some((
                    f.message,
                    message::summary(uid, f.header().unwrap_or_default(), seen(f)),
                ))
            })
            .collect()
    };
    out.sort_by(|a, b| b.0.cmp(&a.0));
    bye(s).await;
    Ok((total, out.into_iter().map(|(_, m)| m).collect()))
}

/// One mail, by its UID. Opening it marks it read, as in any mail app.
pub async fn read(
    spec: &MailAccountSpec,
    pass: &str,
    security: Security,
    folder: &str,
    uid: u32,
) -> Result<MailMessage, Fail> {
    let host = spec.imap_host.as_str();
    let gone = || Fail::Other("That mail isn't there any more.".to_owned());
    let mut s = imap(spec, pass, security).await?;
    timeout(WAIT, s.select(folder))
        .await
        .map_err(|_| Fail::Reach(host.to_owned()))?
        .map_err(lost(host))?;
    let size = {
        let stream = timeout(WAIT, s.uid_fetch(uid.to_string(), "(UID RFC822.SIZE)"))
            .await
            .map_err(|_| Fail::Reach(host.to_owned()))?
            .map_err(lost(host))?;
        let f: Vec<_> = timeout(WAIT, stream.try_collect::<Vec<_>>())
            .await
            .map_err(|_| Fail::Reach(host.to_owned()))?
            .map_err(lost(host))?;
        f.iter().find(|f| f.uid == Some(uid)).ok_or_else(gone)?.size
    };
    if size.unwrap_or(0) > MAX_MAIL_BYTES {
        bye(s).await;
        return Err(Fail::Other(
            "This mail is larger than 25 MB, too large to open in Mail yet.".to_owned(),
        ));
    }
    let read = {
        let stream = timeout(WAIT, s.uid_fetch(uid.to_string(), "(UID FLAGS BODY[])"))
            .await
            .map_err(|_| Fail::Reach(host.to_owned()))?
            .map_err(lost(host))?;
        let f: Vec<_> = timeout(WAIT * 4, stream.try_collect::<Vec<_>>())
            .await
            .map_err(|_| Fail::Reach(host.to_owned()))?
            .map_err(lost(host))?;
        let f = f.iter().find(|f| f.uid == Some(uid)).ok_or_else(gone)?;
        message::read(uid, f.body().ok_or_else(gone)?)
    };
    bye(s).await;
    read.ok_or_else(|| Fail::Other("Mail couldn't read this mail.".to_owned()))
}

/// Puts a copy of a sent mail in the folder `sent`, marked read.
pub async fn keep_copy(
    spec: &MailAccountSpec,
    pass: &str,
    security: Security,
    sent: &str,
    raw: &[u8],
) -> Result<(), Fail> {
    let host = spec.imap_host.as_str();
    let mut s = imap(spec, pass, security).await?;
    timeout(WAIT, s.append(sent, Some("(\\Seen)"), None, raw))
        .await
        .map_err(|_| Fail::Reach(host.to_owned()))?
        .map_err(lost(host))?;
    bye(s).await;
    Ok(())
}

/// Sends `message` through the account's SMTP server.
pub async fn send(
    spec: &MailAccountSpec,
    pass: &str,
    security: Security,
    message: lettre::Message,
) -> Result<(), Fail> {
    use lettre::transport::smtp::authentication::Credentials;
    use lettre::transport::smtp::client::{Tls, TlsParameters};
    use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};

    let host = spec.smtp_host.as_str();
    loopback_only(security, host)?;
    let tls = match security {
        Security::PlainLoopback => Tls::None,
        Security::Tls => {
            let p = TlsParameters::new(host.to_owned())
                .map_err(|_| Fail::Certificate(host.to_owned()))?;
            if spec.smtp_port == 465 {
                Tls::Wrapper(p)
            } else {
                Tls::Required(p)
            }
        }
    };
    let transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
        .port(spec.smtp_port)
        .tls(tls)
        .timeout(Some(WAIT))
        .credentials(Credentials::new(spec.user.clone(), pass.to_owned()))
        .build();
    match transport.send(message).await {
        Ok(_) => Ok(()),
        Err(e) => Err(if e.status().map(u16::from) == Some(535) {
            // Authentication failed.
            Fail::SignIn(host.to_owned())
        } else if e.is_permanent() || e.is_transient() {
            Fail::Other(format!(
                "{host} didn't take this mail. Check the addresses, then try again."
            ))
        } else {
            Fail::Reach(host.to_owned())
        }),
    }
}
