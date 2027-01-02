//! The accounts Mail knows: everything but the app password, in
//! `<data>/pikko/mail/accounts.json` (folder 0700, file 0600). The password
//! is only ever in the keyring ([`crate::secrets`]).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// What the person typed to add an account. The app password is not here:
/// it is typed in the host's own field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailAccountSpec {
    /// The person's name, for From.
    pub name: String,
    pub address: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    /// The user name for both servers (often the address).
    pub user: String,
}

/// One account, as the page sees it. `id` is the address in lower case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/gen/")]
pub struct MailAccount {
    pub id: String,
    pub name: String,
    pub address: String,
    pub imap_host: String,
    pub smtp_host: String,
}

/// At most this many accounts.
pub const MAX_ACCOUNTS: usize = 10;
const MAX_NAME: usize = 100;
const MAX_HOST: usize = 253;
const MAX_ADDRESS: usize = 254;

fn plain(s: &str) -> bool {
    !s.chars()
        .any(|c| c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
}

/// A host name: letters, digits, dots and dashes, no empty label, no label
/// starting or ending with a dash.
pub fn valid_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= MAX_HOST
        && h.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// An address: one `@`, something on both sides, no spaces, brackets or
/// control characters.
pub fn valid_address(a: &str) -> bool {
    let Some((local, domain)) = a.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && a.len() <= MAX_ADDRESS
        && !domain.contains('@')
        && valid_host(domain)
        && plain(a)
        && !a
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '<' | '>' | '"' | ',' | ';' | '(' | ')'))
}

impl MailAccountSpec {
    /// Why the spec can't be used, in words for the person.
    pub fn problem(&self) -> Option<&'static str> {
        if self.name.trim().is_empty() || self.name.chars().count() > MAX_NAME || !plain(&self.name)
        {
            return Some("Type your name, as people should see it.");
        }
        if !valid_address(&self.address) {
            return Some("That email address doesn't look right.");
        }
        if !valid_host(&self.imap_host) {
            return Some("That incoming mail server doesn't look right.");
        }
        if !valid_host(&self.smtp_host) {
            return Some("That outgoing mail server doesn't look right.");
        }
        if self.imap_port == 0 || self.smtp_port == 0 {
            return Some("A port is a number from 1 to 65535.");
        }
        if self.user.trim().is_empty() || self.user.len() > MAX_ADDRESS || !plain(&self.user) {
            return Some("Type the user name your provider gave you.");
        }
        None
    }

    pub fn id(&self) -> String {
        self.address.to_lowercase()
    }

    pub fn view(&self) -> MailAccount {
        MailAccount {
            id: self.id(),
            name: self.name.clone(),
            address: self.address.clone(),
            imap_host: self.imap_host.clone(),
            smtp_host: self.smtp_host.clone(),
        }
    }
}

/// The accounts file.
pub struct Accounts {
    dir: PathBuf,
}

impl Accounts {
    /// `dir` is Mail's own folder (`<data>/pikko/mail`).
    pub fn new(dir: PathBuf) -> Accounts {
        Accounts { dir }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("accounts.json")
    }

    /// Every account, in the order they were added. A missing or unreadable
    /// file is no accounts.
    pub fn all(&self) -> Vec<MailAccountSpec> {
        fs::read(self.file())
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<MailAccountSpec>>(&b).ok())
            .map(|v| v.into_iter().filter(|a| a.problem().is_none()).collect())
            .unwrap_or_default()
    }

    pub fn find(&self, id: &str) -> Option<MailAccountSpec> {
        self.all().into_iter().find(|a| a.id() == id)
    }

    /// Adds or replaces the account with the same address.
    pub fn put(&self, spec: &MailAccountSpec) -> Result<(), String> {
        let mut all = self.all();
        if let Some(a) = all.iter_mut().find(|a| a.id() == spec.id()) {
            *a = spec.clone();
        } else if all.len() >= MAX_ACCOUNTS {
            return Err(format!("Mail keeps at most {MAX_ACCOUNTS} accounts."));
        } else {
            all.push(spec.clone());
        }
        self.write(&all)
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        let mut all = self.all();
        all.retain(|a| a.id() != id);
        self.write(&all)
    }

    fn write(&self, all: &[MailAccountSpec]) -> Result<(), String> {
        const CANT: &str = "Mail couldn't save its list of accounts.";
        make_private_dir(&self.dir).map_err(|_| CANT.to_owned())?;
        let tmp = self.dir.join(".accounts.json.new");
        let body = serde_json::to_vec_pretty(all).map_err(|_| CANT.to_owned())?;
        write_private(&tmp, &body).map_err(|_| CANT.to_owned())?;
        fs::rename(&tmp, self.file()).map_err(|_| CANT.to_owned())
    }
}

fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(body)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn spec() -> MailAccountSpec {
        MailAccountSpec {
            name: "Asha Rao".into(),
            address: "Asha@example.org".into(),
            imap_host: "imap.example.org".into(),
            imap_port: 993,
            smtp_host: "smtp.example.org".into(),
            smtp_port: 465,
            user: "asha@example.org".into(),
        }
    }

    #[test]
    fn hosts_and_addresses() {
        for ok in ["imap.example.org", "127.0.0.1", "localhost", "a-b.c"] {
            assert!(valid_host(ok), "{ok}");
        }
        for bad in [
            "",
            "-a.org",
            "a-.org",
            "a..org",
            "a b.org",
            "a/b",
            "ä.org",
            "a.org:993",
        ] {
            assert!(!valid_host(bad), "{bad}");
        }
        assert!(valid_address("rosa@example.org"));
        for bad in [
            "rosa",
            "@example.org",
            "rosa@",
            "a@b@c.org",
            "Rosa <rosa@example.org>",
            "a b@c.org",
            "a@c.org\n",
        ] {
            assert!(!valid_address(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_spec_says_what_is_wrong() {
        assert_eq!(spec().problem(), None);
        let mut s = spec();
        s.name = "Asha\u{202E}".into();
        assert!(s.problem().is_some());
        let mut s = spec();
        s.imap_port = 0;
        assert_eq!(s.problem(), Some("A port is a number from 1 to 65535."));
        let mut s = spec();
        s.smtp_host = "smtp example".into();
        assert_eq!(
            s.problem(),
            Some("That outgoing mail server doesn't look right.")
        );
    }

    #[test]
    fn kept_privately_and_replaced_by_address() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("pikko/mail");
        let a = Accounts::new(dir.clone());
        assert!(a.all().is_empty());
        a.put(&spec()).unwrap();
        let mut again = spec();
        again.address = "asha@EXAMPLE.org".into();
        again.name = "Asha".into();
        a.put(&again).unwrap();
        assert_eq!(a.all().len(), 1);
        assert_eq!(a.find("asha@example.org").unwrap().name, "Asha");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&dir.join("accounts.json")), 0o600);
        }
        let text = fs::read_to_string(dir.join("accounts.json")).unwrap();
        assert!(!text.to_lowercase().contains("password"), "{text}");
        a.remove("asha@example.org").unwrap();
        assert!(a.all().is_empty());
    }

    #[test]
    fn at_most_ten() {
        let t = tempfile::tempdir().unwrap();
        let a = Accounts::new(t.path().to_path_buf());
        for i in 0..MAX_ACCOUNTS {
            let mut s = spec();
            s.address = format!("a{i}@example.org");
            a.put(&s).unwrap();
        }
        let mut s = spec();
        s.address = "one-more@example.org".into();
        assert_eq!(a.put(&s).unwrap_err(), "Mail keeps at most 10 accounts.");
    }
}
