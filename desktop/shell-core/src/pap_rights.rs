//! The apps' rights as the shell keeps them (Task 24): the person's saved
//! choices in `~/.config/pikko/pap-rights.toml`, the grants of the running
//! screen session, and what the compositor's table is told
//! (`plutos_agent_admin_v1`'s `set_rights` and `clear`).
//!
//! - The shell is the file's only writer (F39): "Always" from agentd's
//!   first-use question, and Settings' changes (`SetRights`). agentd reads
//!   it. The write is atomic (a temporary file, then a rename).
//! - Built-in apps get their defaults (see, see text, act, teach) unless the
//!   file says otherwise; Contacts and any other app get nothing more than
//!   teach until the person answers (F20). A session's grants go when it ends.
//! - Never-show apps (the built-in list and `never-show.toml`) are sent with
//!   the `never_readable` flag and can't be granted anything, Contacts too:
//!   an app that asks first gets no built-in pass. A never-show list that
//!   can't be read lets no app but a built-in one that doesn't ask first
//!   have rights.
//! - A damaged file counts for nothing: built-in apps keep their defaults,
//!   no other app has rights, and the shell never writes over it (fail
//!   closed). The person mends it, or deletes it.
//! - The looking dot (Task 25) lists the apps a screen session reads
//!   ([`reading_list`], from agentd's `PapReading`); its "Stop reading
//!   <App>" takes that app's `see` away for the session, and with it see
//!   text, act and pixels ([`RightsTable::stop_reading`]). Nothing is saved.
//!   The compositor says which apps are read too (`plutos_agent_admin_v1`'s
//!   `reading`, version 3, [`compositor_reading`]): every app whose tree a
//!   reader subscribes to, whatever read asked for it (a session, a local
//!   dump) and wherever its window is. [`reading_list_from`] lists those
//!   first, then what agentd reads that the compositor can't see (pictures,
//!   accessibility trees).
//! - Sites (Task 44a): a browser's page has its site's rights too, under
//!   `[sites."https://…"]` with the browser it was allowed in. The shell
//!   writes them ("Always" to a site's question, Settings' changes through
//!   `SetRights` with the site for the id) and agentd reads them. A
//!   never-show site can't be granted anything. A page is no surface, so
//!   the compositor's rights table never holds a site.
//! - Plutos Browser (Task 45h) stamps its pages' sites itself, and reads a
//!   page for the assistant only on a site the person allowed: the shell
//!   tells it which ([`RightsTable::sites_for`], the sites with `see`, saved
//!   and this session's), through the compositor, which passes the list on
//!   unread (`set_sites`, in [`chunks`]). It is told at start, whenever a
//!   file changes, and on every grant and revoke ([`AdminOp::Sites`] from
//!   [`RightsTable::sync`]). It is only the browser's hint: the input
//!   helper drops a page without `see` whatever the browser sends.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub use pap_tree::{SITE_READERS, Site};
pub use pikko_ipc::pap_rights::{
    AppEntry, BUILTIN_APPS, FIRST_USE_YES, GrantUntil, MAX_APPS, MAX_SITES, Rights, RightsDoc,
    SavedSite, asks_first, defaults_for, is_builtin, valid_app_id,
};

use crate::menubar::plain_text;
use crate::nevershow::NeverShow;

/// The file's name, in `~/.config/pikko`.
pub const FILE_NAME: &str = "pap-rights.toml";
/// A bigger file isn't read (it counts as damaged).
pub const MAX_FILE: u64 = 256 * 1024;
/// `plutos_agent_admin_v1`'s `never_readable` flag.
pub const NEVER_READABLE: u32 = 1;

/// Settings asked for a never-show app.
pub const NEVER_SHOWN: &str = "That app is never shown to the assistant.";
/// Settings asked to change a file that can't be read.
pub const DAMAGED: &str =
    "The list of apps the assistant can use isn't written correctly, so I left it as it is.";
/// Settings named an app id the compositor wouldn't take.
pub const BAD_APP: &str = "That isn't an app I know.";
/// Settings asked for a never-show site (Task 44a).
pub const NEVER_SHOWN_SITE: &str = "That site is never shown to the assistant.";
/// `SetRights` from anything but Settings.
pub const SETTINGS_ONLY: &str = "Only Settings can change this.";
/// `SetRights` while a screen session runs.
pub const STOP_FIRST: &str = "Stop Plutos first to change this.";
/// `SetRights` before the shell has read the rights.
pub const NOT_READY: &str = "The apps' rights aren't ready yet.";

/// The saved choices.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RightsFile {
    pub apps: BTreeMap<String, Rights>,
    /// The sites' saved rights, by site (Task 44a).
    pub sites: BTreeMap<String, SavedSite>,
    /// The file is there but can't be read, or isn't written correctly:
    /// nothing in it counts, and it is never written over.
    pub damaged: bool,
}

/// `$XDG_CONFIG_HOME/pikko/pap-rights.toml`, else `~/.config/pikko/…`.
pub fn default_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })?;
    Some(config.join("pikko").join(FILE_NAME))
}

/// The file's text read.
pub fn parse(text: &str) -> RightsFile {
    let read = toml::from_str::<RightsDoc>(text).ok().and_then(|d| {
        let sites = d.saved_sites(|s| Site::parse(s).is_some())?;
        Some((d.saved()?, sites))
    });
    match read {
        Some((apps, sites)) => RightsFile {
            apps,
            sites,
            damaged: false,
        },
        None => damaged(),
    }
}

fn damaged() -> RightsFile {
    RightsFile {
        damaged: true,
        ..RightsFile::default()
    }
}

/// The file at `path`: missing is no choices yet; unreadable, too big or
/// not written correctly is damaged.
pub fn load(path: &Path) -> RightsFile {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return RightsFile::default(),
        Err(_) => return damaged(),
        Ok(m) if !m.is_file() || m.len() > MAX_FILE => return damaged(),
        Ok(_) => {}
    }
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(_) => damaged(),
    }
}

/// The file's text for `f`.
pub fn to_toml(f: &RightsFile) -> String {
    let body = toml::to_string(&RightsDoc::with_sites(&f.apps, &f.sites)).unwrap_or_default();
    format!(
        "# Which apps Plutos's assistant may see and use. The shell writes this\n\
         # file (Settings, and \"Always\" when you are asked).\n{body}"
    )
}

/// Writes `f` to `path` atomically: a temporary file beside it, flushed to
/// disk, then renamed over it. A damaged file is never written.
pub fn save(path: &Path, f: &RightsFile) -> io::Result<()> {
    if f.damaged {
        return Err(io::Error::other(DAMAGED));
    }
    let dir = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{FILE_NAME}.{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(to_toml(f).as_bytes())?;
        file.sync_all()
    })();
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// What the shell tells the compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminOp {
    Set {
        app_id: String,
        rights: u8,
        flags: u32,
    },
    Clear {
        app_id: String,
    },
    /// A site reader's whole list of sites (Task 45h), as `set_sites`
    /// chunks ([`chunks`]). Only a compositor with `plutos_agent_admin_v1`
    /// version 2 takes it.
    Sites {
        app_id: String,
        chunks: Vec<(Vec<u8>, u32)>,
    },
}

/// The longest chunk of a site list (`set_sites`): a Wayland message is at
/// most 4096 bytes, the app id and the header aside.
pub const SITES_CHUNK_BYTES: usize = 3072;
/// The most bytes of one app's site list (each site and its NUL), under the
/// compositor's 64 KiB for every list. Past it, the sites after are left
/// out: the browser reads fewer, never more.
pub const MAX_SITES_BYTES: usize = 60 * 1024;
/// `set_sites`' flags.
pub const SITES_FIRST: u32 = 1;
pub const SITES_LAST: u32 = 2;

/// `sites` as `set_sites` chunks: NUL-separated origins, at most
/// [`SITES_CHUNK_BYTES`] each, a site never cut, the first flagged first
/// and the last last. No site is one empty chunk, first and last.
pub fn chunks(sites: &[Site]) -> Vec<(Vec<u8>, u32)> {
    let mut out: Vec<Vec<u8>> = vec![Vec::new()];
    for site in sites {
        let s = site.as_str().as_bytes();
        let cur = out.last_mut().expect("one chunk at least");
        if !cur.is_empty() && cur.len() + 1 + s.len() > SITES_CHUNK_BYTES {
            out.push(Vec::new());
        }
        let cur = out.last_mut().expect("one chunk at least");
        if !cur.is_empty() {
            cur.push(0);
        }
        cur.extend_from_slice(s);
    }
    let n = out.len();
    out.into_iter()
        .enumerate()
        .map(|(i, c)| {
            let first = if i == 0 { SITES_FIRST } else { 0 };
            let last = if i + 1 == n { SITES_LAST } else { 0 };
            (c, first | last)
        })
        .collect()
}

/// The compositor's table as the shell keeps it, and what it was told.
#[derive(Debug, Clone)]
pub struct RightsTable {
    saved: RightsFile,
    builtin: BTreeSet<String>,
    never_show: NeverShow,
    session: BTreeMap<String, Rights>,
    /// This screen session's answers about sites (Task 44a).
    session_sites: BTreeMap<String, Rights>,
    pushed: BTreeMap<String, (u8, u32)>,
    /// The site list each site reader was told last (Task 45h).
    pushed_sites: BTreeMap<String, Vec<Site>>,
    /// A screen session runs: Settings can't change the rights until it
    /// ends (Task 25: the assistant must never change its own rights).
    running: bool,
}

impl RightsTable {
    pub fn new(saved: RightsFile, never_show: NeverShow) -> RightsTable {
        RightsTable {
            saved,
            builtin: BUILTIN_APPS.iter().map(|s| s.to_string()).collect(),
            never_show,
            session: BTreeMap::new(),
            session_sites: BTreeMap::new(),
            pushed: BTreeMap::new(),
            pushed_sites: BTreeMap::new(),
            running: false,
        }
    }

    pub fn saved(&self) -> &RightsFile {
        &self.saved
    }

    /// The file changed (read again).
    pub fn set_saved(&mut self, saved: RightsFile) {
        self.saved = saved;
    }

    /// The never-show list changed.
    pub fn set_never_show(&mut self, never_show: NeverShow) {
        self.never_show = never_show;
    }

    fn hidden(&self, app_id: &str) -> bool {
        self.never_show.hides_id(app_id)
    }

    /// A built-in app that doesn't ask first: the never-show list can't
    /// take its defaults. One of `ASKED_FIRST` (Contacts, Text editor) is built in but
    /// counts as an app from outside here, so never-show reaches it.
    fn trusted(&self, app_id: &str) -> bool {
        self.builtin.contains(app_id) && !asks_first(app_id)
    }

    /// What the compositor should hold, by app.
    pub fn wanted(&self) -> BTreeMap<String, (u8, u32)> {
        let mut out: BTreeMap<String, (u8, u32)> = BTreeMap::new();
        for id in &self.builtin {
            out.insert(id.clone(), (defaults_for(id, true).bits(), 0));
        }
        // A never-show list that can't be read: only the built-in apps that
        // don't ask first.
        let others = !self.never_show.hides_everything();
        if others {
            for (id, r) in self.saved.apps.iter().chain(self.session.iter()) {
                if valid_app_id(id) {
                    out.insert(id.clone(), (r.bits(), 0));
                }
            }
        } else {
            for (id, r) in self.saved.apps.iter().chain(self.session.iter()) {
                if self.trusted(id) {
                    out.insert(id.clone(), (r.bits(), 0));
                }
            }
        }
        for id in self.never_show.ids() {
            if valid_app_id(id) && !self.trusted(id) {
                out.insert(id.clone(), (0, NEVER_READABLE));
            }
        }
        // Whatever else says so, a never-show app has nothing.
        for (id, v) in out.iter_mut() {
            if !self.trusted(id) && self.hidden(id) {
                *v = (0, NEVER_READABLE);
            }
        }
        out
    }

    /// What to send so the compositor holds [`wanted`](Self::wanted): a
    /// `set` for each app new or changed, a `clear` for each gone. The
    /// table then counts it as told.
    pub fn sync(&mut self) -> Vec<AdminOp> {
        let wanted = self.wanted();
        let mut ops = Vec::new();
        for id in self.pushed.keys() {
            if !wanted.contains_key(id) {
                ops.push(AdminOp::Clear { app_id: id.clone() });
            }
        }
        for (id, (rights, flags)) in &wanted {
            if self.pushed.get(id) != Some(&(*rights, *flags)) {
                ops.push(AdminOp::Set {
                    app_id: id.clone(),
                    rights: *rights,
                    flags: *flags,
                });
            }
        }
        self.pushed = wanted;
        // Each site reader's list, whole, when it changed (and at first, so
        // a list a shell before this one set goes).
        for id in SITE_READERS {
            let list = self.sites_for(id);
            if self.pushed_sites.get(*id) != Some(&list) {
                ops.push(AdminOp::Sites {
                    app_id: (*id).to_string(),
                    chunks: chunks(&list),
                });
                self.pushed_sites.insert((*id).to_string(), list);
            }
        }
        ops
    }

    /// The compositor knows nothing yet (the admin was bound again): the
    /// next `sync` sends everything.
    pub fn forget_pushed(&mut self) {
        self.pushed.clear();
        self.pushed_sites.clear();
    }

    /// The sites site reader `app_id` (Plutos Browser, [`SITE_READERS`])
    /// may read pages of (Task 45h): those with `see` now, this session's
    /// answer first, else what is saved (none from a damaged file), never a
    /// never-show site, in order, as many as fit [`MAX_SITES_BYTES`]. None
    /// for any other app, or while the app itself may not be seen (the
    /// looking dot's "Stop reading"): the browser's lock comes first.
    pub fn sites_for(&self, app_id: &str) -> Vec<Site> {
        if !SITE_READERS.contains(&app_id) {
            return Vec::new();
        }
        let browser_sees = self
            .wanted()
            .get(app_id)
            .is_some_and(|(r, flags)| *flags == 0 && r & Rights::SEE.bits() != 0);
        if !browser_sees {
            return Vec::new();
        }
        let saved = self
            .saved
            .sites
            .iter()
            .filter(|_| !self.saved.damaged)
            .map(|(s, e)| (s.as_str(), e.rights));
        let mut decided: BTreeMap<&str, Rights> = saved.collect();
        for (s, r) in &self.session_sites {
            decided.insert(s.as_str(), *r);
        }
        let mut out = Vec::new();
        let mut bytes = 0;
        for (s, r) in decided {
            if !r.contains(Rights::SEE) || self.never_show.hides_site(s) {
                continue;
            }
            let Some(site) = Site::parse(s) else { continue };
            let cost = site.as_str().len() + 1;
            if bytes + cost > MAX_SITES_BYTES {
                break;
            }
            bytes += cost;
            out.push(site);
        }
        out
    }

    /// A grant from agentd (`PapGrant`). For always, the file to save, if
    /// it can be: not a damaged file, a never-show app or a bad id.
    pub fn grant(&mut self, app_id: &str, rights: Rights, until: GrantUntil) -> Option<RightsFile> {
        if !valid_app_id(app_id) || self.hidden(app_id) {
            return None;
        }
        let rights = Rights::from_bits(rights.bits());
        self.session.insert(app_id.to_string(), rights);
        if until != GrantUntil::Always || self.saved.damaged {
            return None;
        }
        if self.saved.apps.len() >= MAX_APPS && !self.saved.apps.contains_key(app_id) {
            return None;
        }
        let mut file = self.saved.clone();
        file.apps.insert(app_id.to_string(), rights);
        Some(file)
    }

    /// A site's grant from agentd (`PapGrant` with a site, Task 44a), in
    /// browser `browser`. For always, the file to save, if it can be: not a
    /// damaged file, a never-show site, a site not written as one or a bad
    /// browser id. A site never has more than its browser: that is agentd's
    /// and the helper's to keep, as they read both.
    pub fn grant_site(
        &mut self,
        site: &str,
        browser: &str,
        rights: Rights,
        until: GrantUntil,
    ) -> Option<RightsFile> {
        if Site::parse(site).is_none() || self.never_show.hides_site(site) {
            return None;
        }
        let rights = Rights::from_bits(rights.bits());
        self.session_sites.insert(site.to_string(), rights);
        if until != GrantUntil::Always || self.saved.damaged {
            return None;
        }
        if self.saved.sites.len() >= MAX_SITES && !self.saved.sites.contains_key(site) {
            return None;
        }
        let mut file = self.saved.clone();
        file.sites.insert(
            site.to_string(),
            SavedSite {
                rights,
                browser: valid_app_id(browser).then(|| browser.to_string()),
            },
        );
        Some(file)
    }

    /// Where `site` stands for this session: its answer, else what is
    /// saved; None when neither says (asked on first use). A never-show
    /// site has nothing.
    pub fn site_rights(&self, site: &str) -> Option<Rights> {
        if self.never_show.hides_site(site) {
            return Some(Rights::NONE);
        }
        self.session_sites
            .get(site)
            .copied()
            .or_else(|| self.saved.sites.get(site).map(|s| s.rights))
    }

    /// Settings' `SetRights` for a site (Task 44a): the file to save, with
    /// `site` set to `rights` from now on (this session too). Refused while
    /// a screen session runs, as for an app.
    pub fn set_site_rights(
        &mut self,
        site: &str,
        rights: Rights,
    ) -> Result<RightsFile, &'static str> {
        if self.running {
            return Err(STOP_FIRST);
        }
        if Site::parse(site).is_none() {
            return Err(BAD_APP);
        }
        if self.never_show.hides_site(site) {
            return Err(NEVER_SHOWN_SITE);
        }
        if self.saved.damaged {
            return Err(DAMAGED);
        }
        if self.saved.sites.len() >= MAX_SITES && !self.saved.sites.contains_key(site) {
            return Err(DAMAGED);
        }
        let rights = Rights::from_bits(rights.bits());
        self.session_sites.remove(site);
        let mut file = self.saved.clone();
        let browser = file.sites.get(site).and_then(|s| s.browser.clone());
        file.sites
            .insert(site.to_string(), SavedSite { rights, browser });
        Ok(file)
    }

    /// The screen session ended: its grants go.
    pub fn end_session(&mut self) {
        self.session.clear();
        self.session_sites.clear();
        self.running = false;
    }

    /// agentd is there (again), and says whether a screen session runs now:
    /// the grants this table held for it go, and Settings stays locked
    /// while one runs (the shell may have restarted mid-session), until
    /// agentd says it ended.
    pub fn agent_up(&mut self, screen_session: bool) {
        self.end_session();
        self.running = screen_session;
    }

    /// A screen session is running (agentd said so), or not any more.
    pub fn set_running(&mut self, running: bool) {
        self.running = running;
    }

    /// Whether a screen session is running.
    pub fn running(&self) -> bool {
        self.running
    }

    /// The looking dot's "Stop reading <App>": for the rest of the screen
    /// session the app has its rights without see, see text, act and
    /// pixels (teach stays), so the compositor takes its scenes from the
    /// reader at once. Nothing is saved. False when nothing changes (a bad
    /// id, a never-show app, or nothing left to take).
    pub fn stop_reading(&mut self, app_id: &str) -> bool {
        if !valid_app_id(app_id) || self.hidden(app_id) {
            return false;
        }
        // An app with no entry has its default (teach), as agentd has it.
        let wanted = self.wanted().get(app_id).map(|(r, _)| *r);
        let now = wanted.unwrap_or_else(|| defaults_for(app_id, is_builtin(app_id)).bits());
        let left = Rights::from_bits(now)
            .without(Rights::SEE | Rights::SEE_TEXT | Rights::ACT | Rights::PIXELS);
        if wanted == Some(left.bits()) {
            return false;
        }
        self.session.insert(app_id.to_string(), left);
        true
    }

    /// Settings' `SetRights`: the file to save, with `app_id` set to
    /// `rights` from now on (this session too).
    pub fn set_rights(&mut self, app_id: &str, rights: Rights) -> Result<RightsFile, &'static str> {
        // While Plutos uses the computer, nothing it could reach changes its
        // own rights (fail closed: the person stops it first).
        if self.running {
            return Err(STOP_FIRST);
        }
        if !valid_app_id(app_id) {
            return Err(BAD_APP);
        }
        if self.hidden(app_id) {
            return Err(NEVER_SHOWN);
        }
        if self.saved.damaged {
            return Err(DAMAGED);
        }
        if self.saved.apps.len() >= MAX_APPS && !self.saved.apps.contains_key(app_id) {
            return Err(DAMAGED);
        }
        let rights = Rights::from_bits(rights.bits());
        self.session.remove(app_id);
        let mut file = self.saved.clone();
        file.apps.insert(app_id.to_string(), rights);
        Ok(file)
    }
}

/// The most apps the looking dot lists.
pub const MAX_READING: usize = 16;
/// An app's name in the looking dot is cut to this many characters.
pub const MAX_READING_NAME: usize = 40;

/// One app the looking dot lists: its id (what "Stop reading" names) and
/// its name as shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadingApp {
    pub app_id: String,
    pub name: String,
    /// For a browser, the site of the page read, as people read it
    /// (`mail.example.com`, Task 44a).
    pub site: Option<String>,
}

/// The longest site the looking dot names (a host and a port).
pub const MAX_READING_SITE: usize = 260;

/// A site as the looking dot names it: a host and maybe a port, nothing
/// else, as agentd shows it to the person (KB ADR-0042: in a script of the
/// person's own languages, else `xn--`). The dot shows it as
/// [`Site::host_for`] the session's scripts would: a name in another form
/// is shown in that one.
fn reading_site(site: &str) -> Option<String> {
    if site.len() > MAX_READING_SITE {
        return None;
    }
    // Exactly the host (and port) of a site in one of its forms.
    ["https://", "http://"].iter().find_map(|scheme| {
        let s = Site::from_url(&format!("{scheme}{site}/"))?;
        (s.host() == site || s.ascii_host() == site || s.shown_host() == site)
            .then(|| s.shown_host())
    })
}

/// The looking dot's list from agentd's `PapReading` (`(app id, name)`
/// pairs): each app once, with an id the compositor would take, never a
/// never-show app (it is never read; its name is never shown either), its
/// name made plain and short (outside text), at most [`MAX_READING`].
pub fn reading_list<'a>(
    apps: impl IntoIterator<Item = (&'a str, &'a str)>,
    never_show: &NeverShow,
) -> Vec<ReadingApp> {
    reading_list_with_sites(apps.into_iter().map(|(a, n)| (a, n, None)), never_show)
}

/// [`reading_list`] with each browser's site (Task 44a): a site that isn't
/// a plain host (and port) is left out.
pub fn reading_list_with_sites<'a>(
    apps: impl IntoIterator<Item = (&'a str, &'a str, Option<&'a str>)>,
    never_show: &NeverShow,
) -> Vec<ReadingApp> {
    let mut out: Vec<ReadingApp> = Vec::new();
    for (id, name, site) in apps {
        if out.len() >= MAX_READING {
            break;
        }
        if !valid_app_id(id)
            || never_show.hides_app(Some(id), name)
            || out.iter().any(|a| a.app_id == id)
        {
            continue;
        }
        let mut name = plain_text(name, MAX_READING_NAME);
        if name.is_empty() {
            name = plain_text(id.rsplit('.').next().unwrap_or(id), MAX_READING_NAME);
        }
        out.push(ReadingApp {
            app_id: id.to_string(),
            name,
            site: site.and_then(reading_site),
        });
    }
    out
}

/// What the compositor says is read (`plutos_agent_admin_v1.reading`): the
/// apps with a tree a reader subscribes to, by identity, and whether the
/// compositor cut its list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompositorReading {
    pub apps: Vec<String>,
    pub more: bool,
}

/// `reading`'s `more` flag.
pub const READING_MORE: u32 = 1;

/// The `reading` event as it came: NUL-terminated identities and its flags.
/// An identity the compositor would never send (not UTF-8, not an app id)
/// is left out, as is a repeat.
pub fn compositor_reading(apps: &[u8], flags: u32) -> CompositorReading {
    let mut out: Vec<String> = Vec::new();
    for id in apps.split(|b| *b == 0) {
        let Ok(id) = std::str::from_utf8(id) else {
            continue;
        };
        if valid_app_id(id) && !out.iter().any(|a| a == id) {
            out.push(id.to_string());
        }
    }
    CompositorReading {
        apps: out,
        more: flags & READING_MORE != 0,
    }
}

/// The looking dot's list, and whether more apps are read than it names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadingList {
    pub apps: Vec<ReadingApp>,
    pub more: bool,
}

/// The looking dot's list: the apps the compositor says are
/// read, in its order, then those agentd says its session reads that the
/// compositor didn't name (its pictures and accessibility reads), at most
/// [`MAX_READING`]. An app agentd names keeps agentd's name and site;
/// another is named by `name_of` (its desktop entry), else by its id.
/// Never a never-show app. `agentd` is already a [`reading_list`]. With no
/// word from the compositor (`None`: one older than version 3, or none),
/// agentd's list alone, as before.
pub fn reading_list_from(
    compositor: Option<&CompositorReading>,
    agentd: &[ReadingApp],
    name_of: impl Fn(&str) -> Option<String>,
    never_show: &NeverShow,
) -> ReadingList {
    let Some(compositor) = compositor else {
        return ReadingList {
            apps: agentd.iter().take(MAX_READING).cloned().collect(),
            more: agentd.len() > MAX_READING,
        };
    };
    let mut out = ReadingList {
        apps: Vec::new(),
        more: compositor.more,
    };
    fn add(out: &mut ReadingList, app: ReadingApp) {
        if out.apps.iter().any(|a| a.app_id == app.app_id) {
            return;
        }
        if out.apps.len() >= MAX_READING {
            out.more = true;
        } else {
            out.apps.push(app);
        }
    }
    for id in &compositor.apps {
        if let Some(a) = agentd.iter().find(|a| a.app_id == *id) {
            add(&mut out, a.clone());
            continue;
        }
        let name = name_of(id).unwrap_or_default();
        for app in reading_list([(id.as_str(), name.as_str())], never_show) {
            add(&mut out, app);
        }
    }
    for a in agentd {
        add(&mut out, a.clone());
    }
    out
}

/// The Settings app's id: only its process may call `SetRights`.
pub const SETTINGS_APP: &str = "org.pikkoos.Settings";

/// The App store's id: only its process may call `LaunchApp`.
pub const STORE_APP: &str = "org.pikkoos.AppStore";

/// What another caller of `LaunchApp` is told.
pub const STORE_ONLY: &str = "Only the App store may open an app this way.";

/// [`app_scope`] for Settings.
pub fn settings_scope(cgroup: &str) -> bool {
    app_scope(cgroup, SETTINGS_APP)
}

/// True when `cgroup` (a process's `/proc/<pid>/cgroup`) puts it in the
/// built-in app `app`'s own unit, as the dock starts it:
/// `app-pikko-org.pikkoos.Settings@<random>.service` (or with another
/// launcher word, or none). Any other app that `pikko-app` hosts, a made app
/// or an outside one included, is not it.
pub fn app_scope(cgroup: &str, app: &str) -> bool {
    cgroup
        .lines()
        .filter_map(|l| l.rsplit(':').next())
        .flat_map(|path| path.rsplit('/'))
        .any(|seg| {
            let Some(rest) = seg
                .strip_prefix("app-")
                .and_then(|r| r.strip_suffix(".service"))
            else {
                return false;
            };
            let Some((name, random)) = rest.split_once('@') else {
                return false;
            };
            if random.is_empty() || !random.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return false;
            }
            let name = name.replace("\\x2d", "-");
            name == app
                || name.strip_suffix(app).is_some_and(|launcher| {
                    launcher
                        .strip_suffix('-')
                        .is_some_and(|w| !w.is_empty() && !w.contains('.') && !w.contains('-'))
                })
        })
}
