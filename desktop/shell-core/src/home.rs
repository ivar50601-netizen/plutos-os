//! The conversation home's pure parts:
//! the saved thread (4), file tokens, and the standing jobs as the page
//! sees them.
//!
//! The thread is a local file the page never touches. The page's text is
//! checked for its envelope and size, files are kept by path on disk and by
//! token on the page (the bridge never carries a path), and the oldest items
//! go first when it grows.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use pikko_bridge::{HomeClockRow, HomeFile, HomeJob, HomeJobState, HomeReview, RingKind};
use pikko_ipc::{ClockKind, ClockRow, FileHit, JobView, ReviewView};
use serde_json::{Map, Value};

/// The newest this many items are kept.
pub const MAX_ITEMS: usize = 400;
/// The saved file is at most this many bytes.
pub const MAX_BYTES: usize = 512 * 1024;
/// The most the page may send in one save (it is cut to the limits above).
pub const MAX_SAVE_BYTES: usize = 2 * 1024 * 1024;

const FILE: &str = "thread.json";
const EMPTY: &str = r#"{"v":1,"items":[]}"#;

/// Why a save was refused, in plain words.
pub const NOT_A_THREAD: &str = "That isn't a conversation I can keep.";
pub const TOO_BIG: &str = "That conversation is too big to keep.";

/// Tokens for the files on the page: a path never reaches it.
#[derive(Debug, Default)]
pub struct FileTokens {
    next: u32,
    paths: HashMap<String, PathBuf>,
}

impl FileTokens {
    /// A new token for `path` (the same path may have several).
    pub fn issue(&mut self, path: PathBuf) -> String {
        self.next += 1;
        let token = format!("f{}", self.next);
        self.paths.insert(token.clone(), path);
        token
    }

    pub fn path(&self, token: &str) -> Option<&Path> {
        self.paths.get(token).map(PathBuf::as_path)
    }

    /// Forgets every token not in `keep`. Called after a save: the tokens
    /// still in the saved thread are the only ones that can be opened.
    pub fn retain_only(&mut self, keep: &[String]) {
        self.paths.retain(|t, _| keep.contains(t));
    }
}

fn items_of(v: &mut Value) -> Option<&mut Vec<Value>> {
    v.get_mut("items")?.as_array_mut()
}

/// The saved thread as the page gets it: each file's `path` is swapped for a
/// `token` issued from `tokens`. Text that does not read as a thread is not
/// returned (`None`).
pub fn to_page(disk: &str, tokens: &mut FileTokens) -> Option<String> {
    let mut v: Value = serde_json::from_str(disk).ok()?;
    if v.get("v") != Some(&Value::from(1)) {
        return None;
    }
    for item in items_of(&mut v)? {
        let o = item.as_object_mut()?;
        if o.get("kind").and_then(Value::as_str) == Some("file")
            && let Some(Value::String(p)) = o.remove("path")
        {
            let token = tokens.issue(PathBuf::from(p));
            o.insert("token".into(), Value::String(token));
        }
    }
    serde_json::to_string(&v).ok()
}

/// The page's thread as it is saved: tokens back to paths (an item whose
/// token this session does not know is dropped), the envelope and each
/// item's `id` and `kind` checked, and the oldest items dropped until it is
/// within [`MAX_ITEMS`] and [`MAX_BYTES`] (open approvals and job cards,
/// `"open": true`, go last). Returns the text and the tokens it keeps.
pub fn to_disk(page: &str, tokens: &FileTokens) -> Result<(String, Vec<String>), &'static str> {
    if page.len() > MAX_SAVE_BYTES {
        return Err(TOO_BIG);
    }
    let mut v: Value = serde_json::from_str(page).map_err(|_| NOT_A_THREAD)?;
    let obj = v.as_object_mut().ok_or(NOT_A_THREAD)?;
    if obj.get("v") != Some(&Value::from(1)) {
        return Err(NOT_A_THREAD);
    }
    // Only the envelope's own keys are kept.
    obj.retain(|k, _| k == "v" || k == "items");
    let items = obj
        .get_mut("items")
        .and_then(Value::as_array_mut)
        .ok_or(NOT_A_THREAD)?;
    let mut kept: Vec<Value> = Vec::with_capacity(items.len());
    let mut used = Vec::new();
    for mut item in std::mem::take(items) {
        let Some(o) = item.as_object_mut() else {
            return Err(NOT_A_THREAD);
        };
        let id_ok = o
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty() && s.len() <= 80);
        let kind_ok = o
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty() && s.len() <= 24);
        if !id_ok || !kind_ok {
            return Err(NOT_A_THREAD);
        }
        if o.get("kind").and_then(Value::as_str) == Some("file") {
            let Some(Value::String(token)) = o.remove("token") else {
                continue;
            };
            let Some(path) = tokens.path(&token) else {
                continue;
            };
            o.insert(
                "path".into(),
                Value::String(path.to_string_lossy().into_owned()),
            );
            used.push(token);
        }
        kept.push(item);
    }
    let open = |v: &Value| v.get("open") == Some(&Value::Bool(true));
    let mut text;
    loop {
        let mut env = Map::new();
        env.insert("v".into(), Value::from(1));
        env.insert("items".into(), Value::Array(kept.clone()));
        text = serde_json::to_string(&Value::Object(env)).map_err(|_| NOT_A_THREAD)?;
        if kept.len() <= MAX_ITEMS && text.len() <= MAX_BYTES {
            break;
        }
        let oldest = kept.iter().position(|i| !open(i)).unwrap_or(0);
        if kept.is_empty() {
            return Err(TOO_BIG);
        }
        kept.remove(oldest);
    }
    // The tokens of items that were dropped for size are not kept.
    let still: Vec<String> = kept
        .iter()
        .filter(|i| i.get("kind").and_then(Value::as_str) == Some("file"))
        .filter_map(|i| i.get("path").and_then(Value::as_str))
        .filter_map(|p| {
            used.iter()
                .find(|t| tokens.path(t).is_some_and(|tp| tp.to_string_lossy() == p))
                .cloned()
        })
        .collect();
    Ok((text, still))
}

/// The thread file in `dir` (created 0700, the file 0600).
pub struct ThreadStore {
    dir: PathBuf,
}

/// What loading found.
#[derive(Debug, PartialEq, Eq)]
pub struct Loaded {
    /// The page's thread (an empty one when there is none).
    pub json: String,
    /// A thread was there but unreadable; it was moved aside as
    /// `thread.json.bad`, and the person is told once.
    pub damaged: bool,
}

impl ThreadStore {
    pub fn new(dir: PathBuf) -> ThreadStore {
        ThreadStore { dir }
    }

    pub fn file(&self) -> PathBuf {
        self.dir.join(FILE)
    }

    pub fn load(&self, tokens: &mut FileTokens) -> Loaded {
        let file = self.file();
        let Ok(disk) = std::fs::read_to_string(&file) else {
            return Loaded {
                json: EMPTY.into(),
                damaged: false,
            };
        };
        match to_page(&disk, tokens) {
            Some(json) => Loaded {
                json,
                damaged: false,
            },
            None => {
                let _ = std::fs::rename(&file, self.dir.join(format!("{FILE}.bad")));
                Loaded {
                    json: EMPTY.into(),
                    damaged: true,
                }
            }
        }
    }

    /// Writes the page's thread; returns the tokens it keeps.
    pub fn save(&self, page: &str, tokens: &FileTokens) -> Result<Vec<String>, String> {
        let (text, keep) = to_disk(page, tokens).map_err(str::to_owned)?;
        self.write(text.as_bytes())
            .map_err(|e| format!("I couldn't keep the conversation: {e}"))?;
        Ok(keep)
    }

    /// Deletes the saved thread.
    pub fn clear(&self) -> std::io::Result<()> {
        match std::fs::remove_file(self.file()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)?;
        let temp = self.dir.join(format!("{FILE}.tmp"));
        {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&temp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        std::fs::rename(&temp, self.file())
    }
}

/// Words from agentd or the model, made plain for the page (control
/// characters and bidi tricks gone, one long line at most).
pub fn clean_text(s: &str) -> String {
    pikko_syscore::text::clean_label(s, 600)
}

// ------------------------------------------------------------ alarms and timers

/// The alarms and timers of an answer, for the page.
pub fn home_clock(rows: &[ClockRow]) -> Vec<HomeClockRow> {
    let plain = |s: &str| pikko_syscore::text::clean_label(s, 120);
    rows.iter()
        .map(|r| HomeClockRow {
            id: r.id,
            kind: match r.kind {
                ClockKind::Alarm => RingKind::Alarm,
                ClockKind::Timer => RingKind::Timer,
            },
            title: plain(&r.title),
            when: plain(&r.when),
            on: r.on,
            name: r.name.as_deref().map(plain).filter(|n| !n.is_empty()),
        })
        .collect()
}

// ------------------------------------------------------------ files

/// A found file as a card's data: a token, its name, the last two folders
/// for display, its size in KB and its time.
pub fn home_file(hit: &FileHit, tokens: &mut FileTokens) -> HomeFile {
    let path = Path::new(&hit.path);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder: Vec<String> = path
        .parent()
        .map(|p| {
            p.components()
                .rev()
                .take(2)
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter(|s| s != "/")
        .collect();
    HomeFile {
        token: tokens.issue(path.to_path_buf()),
        name: pikko_syscore::text::clean_label(&name, 120),
        folder: pikko_syscore::text::clean_label(&folder.join(" › "), 120),
        size_kb: hit
            .size
            .map(|b| u32::try_from(b.div_ceil(1024)).unwrap_or(u32::MAX)),
        modified_unix: hit.modified.and_then(|m| u32::try_from(m).ok()),
    }
}

// ------------------------------------------------------------ jobs

/// A job as agentd lists it, as the page sees it. The two types read each
/// other's JSON (a bridge test checks it); `None` if one does not.
pub fn home_job(job: &JobView) -> Option<HomeJob> {
    let mut v = serde_json::to_value(job).ok()?;
    let o = v.as_object_mut()?;
    o.remove("runs_today");
    // agentd leaves out what is empty; the page's type has every field.
    for k in ["builtin", "step", "of", "last_run_unix", "next_run_unix"] {
        o.entry(k).or_insert(Value::Null);
    }
    for k in ["looks_at", "asks_first", "never"] {
        o.entry(k).or_insert_with(|| Value::Array(Vec::new()));
    }
    for k in ["does", "status"] {
        o.entry(k).or_insert_with(|| Value::String(String::new()));
    }
    // The texts are the person's own words or agentd's; made plain here.
    for k in ["name", "what", "does", "status"] {
        if let Some(Value::String(s)) = o.get_mut(k) {
            *s = pikko_syscore::text::clean_label(s, 200);
        }
    }
    serde_json::from_value(v).ok()
}

/// A run's review as the page sees it (agent mode). The names are agentd's
/// words and the person's own file names, made plain here; sizes become
/// whole KB (no 64-bit number crosses the bridge); a preview keeps its line
/// breaks. `None` if the two types stop reading each other's JSON.
pub fn home_review(v: &ReviewView) -> Option<HomeReview> {
    let mut v = serde_json::to_value(v).ok()?;
    let o = v.as_object_mut()?;
    for k in ["job", "keep_until_unix", "ask"] {
        o.entry(k).or_insert(Value::Null);
    }
    o.entry("damaged").or_insert(Value::Bool(false));
    o.entry("notice")
        .or_insert_with(|| Value::String(String::new()));
    for k in ["label", "notice"] {
        if let Some(Value::String(s)) = o.get_mut(k) {
            *s = pikko_syscore::text::clean_label(s, 200);
        }
    }
    for line in o.get_mut("lines")?.as_array_mut()? {
        let l = line.as_object_mut()?;
        let size = l.remove("size").and_then(|s| s.as_u64());
        l.insert(
            "size_kb".into(),
            size.map_or(Value::Null, |b| {
                Value::from(b.div_ceil(1024).min(u32::MAX as u64))
            }),
        );
        l.remove("via");
        l.remove("change_id");
        for k in ["from_dir", "to_dir", "preview"] {
            l.entry(k).or_insert(Value::Null);
        }
        for k in ["label", "app", "summary_line", "from_dir", "to_dir"] {
            if let Some(Value::String(s)) = l.get_mut(k) {
                *s = pikko_syscore::text::clean_label(s, 200);
            }
        }
        if let Some(Value::String(s)) = l.get_mut("preview") {
            *s = s
                .lines()
                .take(8)
                .map(|t| pikko_syscore::text::clean_label(t, 120))
                .collect::<Vec<_>>()
                .join("\n");
        }
    }
    serde_json::from_value(v).ok()
}

/// How many jobs are running and how many wait for the person.
pub fn jobs_running(jobs: &[HomeJob]) -> (u32, u32) {
    let n = |s: HomeJobState| jobs.iter().filter(|j| j.state == s).count() as u32;
    (n(HomeJobState::Running), n(HomeJobState::Waiting))
}

/// Where the home is, for the menu bar's mark for its questions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HomeScene {
    /// A home surface is open.
    pub home: bool,
    /// A dock is open: it draws its questions over the windows itself.
    pub dock: bool,
    /// The home is a side panel over the windows.
    pub panel: bool,
    /// The home is held over the windows (a Super tap), with the keyboard.
    pub held: bool,
}

/// How many of the home's questions the menu bar marks: the ones waiting
/// for an answer, while windows cover the home (a window that isn't
/// minimised, and the home is neither a side panel nor held over them; a
/// dock shows its own). 0 is no mark.
pub fn covered_questions(
    waiting: usize,
    windows: &[crate::toplevel::Toplevel],
    scene: HomeScene,
) -> u32 {
    let covered = scene.home
        && !scene.dock
        && !scene.panel
        && !scene.held
        && windows.iter().any(|w| !w.minimised);
    if covered {
        u32::try_from(waiting).unwrap_or(u32::MAX)
    } else {
        0
    }
}

/// The count the menu bar's mark shows, kept so that only a change is sent.
#[derive(Debug, Default)]
pub struct QuestionMark {
    shown: u32,
}

impl QuestionMark {
    /// The count shown now (0: no mark).
    pub fn shown(&self) -> u32 {
        self.shown
    }

    /// The count for now ([`covered_questions`]); `Some` when it differs
    /// from the one shown, to be sent to the menu bar.
    pub fn update(
        &mut self,
        waiting: usize,
        windows: &[crate::toplevel::Toplevel],
        scene: HomeScene,
    ) -> Option<u32> {
        let n = covered_questions(waiting, windows, scene);
        (std::mem::replace(&mut self.shown, n) != n).then_some(n)
    }
}

/// The apps open under the home, for the line under its greeting while it
/// is up over them (a Super tap): each app with a window that isn't
/// minimised, once, in the order their windows opened, by the name the
/// shut-down dialog lists it under.
pub fn open_apps(
    windows: &[crate::toplevel::Toplevel],
    apps: &[crate::appmatch::AppEntry],
) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for w in windows.iter().filter(|w| !w.minimised) {
        let name = crate::power::app_name(w, apps);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The order the windows were last in front (activated), the one in front
/// last, for the home held over them (ADR-0066): which window gets the
/// keyboard when the home is put back from an app chosen on it (plutos-os
/// issue 753), and whether a full-screen window is in front on its screen
/// (754). The compositor says
/// which window is activated, not how they are stacked; the one activated
/// last on a screen is the one in front there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrontOrder {
    ids: Vec<crate::toplevel::ToplevelId>,
}

impl FrontOrder {
    /// The windows now: closed ones are forgotten, new ones go behind the
    /// others, the activated one goes in front.
    pub fn seen(&mut self, windows: &[crate::toplevel::Toplevel]) {
        self.ids.retain(|id| windows.iter().any(|w| w.id == *id));
        for w in windows {
            if !self.ids.contains(&w.id) {
                self.ids.insert(0, w.id);
            }
        }
        if let Some(w) = windows.iter().find(|w| w.activated) {
            self.ids.retain(|id| *id != w.id);
            self.ids.push(w.id);
        }
    }

    /// The window in front among those `pick` takes that aren't minimised.
    fn front<'a>(
        &self,
        windows: &'a [crate::toplevel::Toplevel],
        pick: impl Fn(&crate::toplevel::Toplevel) -> bool,
    ) -> Option<&'a crate::toplevel::Toplevel> {
        self.ids
            .iter()
            .rev()
            .filter_map(|id| windows.iter().find(|w| w.id == *id))
            .find(|w| !w.minimised && pick(w))
    }

    /// The window in front on the screen `output` (a connector name).
    pub fn front_on(
        &self,
        windows: &[crate::toplevel::Toplevel],
        output: &str,
    ) -> Option<crate::toplevel::ToplevelId> {
        self.front(windows, |w| w.outputs.iter().any(|o| o == output))
            .map(|w| w.id)
    }

    /// The window in front on `output` is full screen: the home held over
    /// it goes above it (labwc hides the Top layer there) and covers the
    /// whole screen.
    pub fn full_screen_on(&self, windows: &[crate::toplevel::Toplevel], output: &str) -> bool {
        self.front(windows, |w| w.outputs.iter().any(|o| o == output))
            .is_some_and(|w| w.fullscreen)
    }

    /// The window in front of the installed app `desktop_id`, by the app
    /// each window belongs to (`appmatch`); a minimised one when it has no
    /// other.
    pub fn front_of_app(
        &self,
        windows: &[crate::toplevel::Toplevel],
        apps: &[crate::appmatch::AppEntry],
        desktop_id: &str,
    ) -> Option<crate::toplevel::ToplevelId> {
        let of_app = |w: &crate::toplevel::Toplevel| {
            crate::appmatch::match_app(&w.app_id, apps).as_deref() == Some(desktop_id)
        };
        self.front(windows, of_app)
            .or_else(|| {
                self.ids
                    .iter()
                    .rev()
                    .filter_map(|id| windows.iter().find(|w| w.id == *id))
                    .find(|w| of_app(w))
            })
            .map(|w| w.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shown(id: u32, app_id: &str, output: &str) -> crate::toplevel::Toplevel {
        crate::toplevel::Toplevel {
            id,
            app_id: app_id.into(),
            title: "Bakery plan".into(),
            outputs: vec![output.into()],
            ..crate::toplevel::Toplevel::default()
        }
    }

    #[test]
    fn the_window_activated_last_on_a_screen_is_in_front_there() {
        let mut order = FrontOrder::default();
        let mut windows = vec![
            shown(1, "org.pikkoos.Office", "HEADLESS-1"),
            shown(2, "org.pikkoos.Files", "HEADLESS-2"),
            shown(3, "org.pikkoos.Notes", "HEADLESS-2"),
        ];
        windows[2].activated = true;
        order.seen(&windows);
        assert_eq!(order.front_on(&windows, "HEADLESS-2"), Some(3));
        assert_eq!(order.front_on(&windows, "HEADLESS-1"), Some(1));
        // Files is activated: Notes stays activated-before, behind it.
        windows[2].activated = false;
        windows[1].activated = true;
        order.seen(&windows);
        assert_eq!(order.front_on(&windows, "HEADLESS-2"), Some(2));
        // The window on the home's screen is activated: on the other screen
        // Files is still the one in front.
        windows[1].activated = false;
        windows[0].activated = true;
        order.seen(&windows);
        assert_eq!(order.front_on(&windows, "HEADLESS-2"), Some(2));
        // Minimised, it isn't in front any more; closed, it is forgotten.
        windows[1].minimised = true;
        assert_eq!(order.front_on(&windows, "HEADLESS-2"), Some(3));
        windows.remove(2);
        order.seen(&windows);
        assert_eq!(order.front_on(&windows, "HEADLESS-2"), None);
        assert_eq!(order.front_on(&windows, "HEADLESS-3"), None);
    }

    #[test]
    fn a_window_that_opens_unactivated_goes_behind_the_others() {
        let mut order = FrontOrder::default();
        let mut windows = vec![shown(1, "org.pikkoos.Office", "HEADLESS-1")];
        windows[0].activated = true;
        order.seen(&windows);
        windows.push(shown(2, "org.pikkoos.Files", "HEADLESS-1"));
        order.seen(&windows);
        assert_eq!(order.front_on(&windows, "HEADLESS-1"), Some(1));
    }

    #[test]
    fn full_screen_counts_only_for_the_window_in_front_on_that_screen() {
        let mut order = FrontOrder::default();
        let mut windows = vec![
            shown(1, "org.pikkoos.Video", "HEADLESS-1"),
            shown(2, "org.pikkoos.Files", "HEADLESS-1"),
        ];
        windows[0].fullscreen = true;
        windows[0].activated = true;
        order.seen(&windows);
        assert!(order.full_screen_on(&windows, "HEADLESS-1"));
        assert!(!order.full_screen_on(&windows, "HEADLESS-2"));
        // Files in front of the full-screen video.
        windows[0].activated = false;
        windows[1].activated = true;
        order.seen(&windows);
        assert!(!order.full_screen_on(&windows, "HEADLESS-1"));
        // Files minimised: the video is in front again.
        windows[1].activated = false;
        windows[1].minimised = true;
        order.seen(&windows);
        assert!(order.full_screen_on(&windows, "HEADLESS-1"));
    }

    #[test]
    fn an_app_chosen_on_the_home_is_found_by_its_window_in_front() {
        use crate::appmatch::AppEntry;
        let apps = [
            AppEntry {
                id: "org.pikkoos.Files.desktop".into(),
                name: "Files".into(),
                wm_class: None,
            },
            AppEntry {
                id: "org.pikkoos.Office.desktop".into(),
                name: "Office".into(),
                wm_class: None,
            },
        ];
        let mut order = FrontOrder::default();
        let mut windows = vec![
            shown(1, "org.pikkoos.Files", "HEADLESS-1"),
            shown(2, "org.pikkoos.Files", "HEADLESS-1"),
            shown(3, "org.pikkoos.Office", "HEADLESS-1"),
        ];
        windows[0].activated = true;
        order.seen(&windows);
        windows[0].activated = false;
        windows[2].activated = true;
        order.seen(&windows);
        let files = "org.pikkoos.Files.desktop";
        assert_eq!(order.front_of_app(&windows, &apps, files), Some(1));
        assert_eq!(
            order.front_of_app(&windows, &apps, "org.pikkoos.Office.desktop"),
            Some(3)
        );
        assert_eq!(
            order.front_of_app(&windows, &apps, "org.pikkoos.Notes.desktop"),
            None
        );
        // Only minimised windows: the one in front of those.
        windows[0].minimised = true;
        windows[1].minimised = true;
        assert_eq!(order.front_of_app(&windows, &apps, files), Some(1));
    }

    #[test]
    fn open_apps_names_each_app_with_a_window_up_once() {
        use crate::appmatch::AppEntry;
        use crate::toplevel::Toplevel;
        let apps = [AppEntry {
            id: "org.pikkoos.Office.desktop".into(),
            name: "Office".into(),
            wm_class: None,
        }];
        let win = |id: u32, app_id: &str, minimised: bool| Toplevel {
            id,
            app_id: app_id.into(),
            title: "Bakery plan".into(),
            minimised,
            ..Toplevel::default()
        };
        let windows = [
            win(1, "org.pikkoos.Office", false),
            win(2, "org.pikkoos.Files", false),
            win(3, "org.pikkoos.Office", false),
            win(4, "org.pikkoos.Notes", true),
        ];
        assert_eq!(open_apps(&windows, &apps), ["Office", "Files"]);
        assert!(
            open_apps(&windows[3..], &apps).is_empty(),
            "a minimised window isn't open over the home"
        );
        assert!(open_apps(&[], &apps).is_empty());
    }

    #[test]
    fn a_review_reaches_the_page_plain_and_without_paths() {
        use pikko_ipc::{ChangeWhat, LineState, ReviewLine, ReviewStatus, Via};
        let line = |what, label: &str| ReviewLine {
            id: uuid::Uuid::new_v4(),
            what,
            label: label.into(),
            app: "Files".into(),
            via: Via::Direct,
            state: LineState::Kept,
            summary_line: "Moved".into(),
            from_dir: Some("Downloads".into()),
            to_dir: Some("Documents/Physics".into()),
            size: Some(1500),
            preview: Some("one\ntwo\u{7}\nthree".into()),
            change_id: Some(uuid::Uuid::new_v4()),
        };
        let v = ReviewView {
            run: uuid::Uuid::new_v4(),
            job: None,
            label: "Tidy\u{202e} my Downloads".into(),
            state: ReviewStatus::Open,
            lines: vec![
                line(ChangeWhat::Moved, "lab.pdf"),
                line(ChangeWhat::Created, "Physics"),
            ],
            damaged: false,
            keep_until_unix: Some(1_800_000_000),
            ask: None,
            notice: String::new(),
        };
        let r = home_review(&v).expect("the types read each other");
        assert_eq!(r.label, "Tidy my Downloads", "bidi tricks are gone");
        assert_eq!(r.lines.len(), 2);
        assert_eq!(r.lines[0].size_kb, Some(2), "1500 bytes is 2 KB");
        assert_eq!(r.lines[0].preview.as_deref(), Some("one\ntwo\nthree"));
        assert_eq!(r.keep_until_unix, Some(1_800_000_000));
        assert!(!r.damaged && r.notice.is_empty() && r.job.is_none());
        // Nothing but names and words crosses.
        let wire = serde_json::to_string(&r).unwrap();
        assert!(
            !wire.contains("change_id") && !wire.contains("/home"),
            "{wire}"
        );
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pikko-home-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn msg(i: usize) -> Value {
        json!({"id": format!("m{i}"), "kind": "assistant", "at": i, "text": format!("hello {i}")})
    }

    fn thread(items: Vec<Value>) -> String {
        json!({"v": 1, "items": items}).to_string()
    }

    #[test]
    fn the_alarms_of_an_answer_are_made_plain() {
        let row = |kind, title: &str, name: Option<&str>| ClockRow {
            id: 3,
            kind,
            title: title.into(),
            when: "Weekdays".into(),
            on: true,
            name: name.map(str::to_owned),
        };
        let rows = home_clock(&[
            row(ClockKind::Alarm, "7:00", Some("Yo\u{202e}ga\u{7}")),
            row(ClockKind::Timer, "10 minute timer", Some("\u{202e}")),
            row(ClockKind::Timer, "5 minute timer", None),
        ]);
        assert_eq!(rows[0].kind, RingKind::Alarm);
        assert_eq!(
            (rows[0].title.as_str(), rows[0].when.as_str()),
            ("7:00", "Weekdays")
        );
        assert_eq!(rows[0].name.as_deref(), Some("Yoga"));
        assert_eq!((rows[1].kind, &rows[1].name), (RingKind::Timer, &None));
        assert_eq!(rows[2].name, None);
    }

    #[test]
    fn a_path_never_reaches_the_page_and_a_token_goes_back_to_it() {
        let dir = tmp("tokens");
        let store = ThreadStore::new(dir.clone());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            store.file(),
            thread(vec![json!({"id": "f", "kind": "file", "path": "/home/asha/Documents/plan.xlsx", "name": "plan.xlsx"})]),
        )
        .unwrap();
        let mut tokens = FileTokens::default();
        let loaded = store.load(&mut tokens);
        assert!(!loaded.damaged);
        assert!(!loaded.json.contains("/home/asha"), "{}", loaded.json);
        let page: Value = serde_json::from_str(&loaded.json).unwrap();
        let token = page["items"][0]["token"].as_str().unwrap().to_owned();
        assert_eq!(
            tokens.path(&token),
            Some(Path::new("/home/asha/Documents/plan.xlsx"))
        );
        // Saving puts the path back on disk, and the page's copy has none.
        let keep = store.save(&loaded.json, &tokens).unwrap();
        assert_eq!(keep, vec![token]);
        let on_disk = std::fs::read_to_string(store.file()).unwrap();
        assert!(on_disk.contains("/home/asha/Documents/plan.xlsx") && !on_disk.contains("token"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_token_this_session_never_issued_drops_the_card() {
        let tokens = FileTokens::default();
        let page = thread(vec![
            msg(1),
            json!({"id": "f", "kind": "file", "token": "f99", "name": "x"}),
            json!({"id": "g", "kind": "file", "path": "/etc/passwd", "name": "y"}),
        ]);
        let (text, keep) = to_disk(&page, &tokens).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["items"].as_array().unwrap().len(), 1, "{text}");
        assert!(keep.is_empty() && !text.contains("/etc/passwd"));
    }

    #[test]
    fn the_envelope_and_each_item_are_checked() {
        let t = FileTokens::default();
        for bad in [
            "not json",
            "[]",
            r#"{"v":2,"items":[]}"#,
            r#"{"v":1}"#,
            r#"{"v":1,"items":["x"]}"#,
            r#"{"v":1,"items":[{"kind":"assistant"}]}"#,
            r#"{"v":1,"items":[{"id":"a"}]}"#,
            r#"{"v":1,"items":[{"id":"a","kind":"this-kind-name-is-way-too-long-to-keep"}]}"#,
        ] {
            assert_eq!(to_disk(bad, &t).unwrap_err(), NOT_A_THREAD, "{bad}");
        }
        let huge = "x".repeat(MAX_SAVE_BYTES + 1);
        assert_eq!(to_disk(&huge, &t).unwrap_err(), TOO_BIG);
        // Other top-level keys are not kept.
        let (text, _) = to_disk(&json!({"v":1,"items":[],"evil":"x"}).to_string(), &t).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            serde_json::from_str::<Value>(EMPTY).unwrap()
        );
    }

    #[test]
    fn the_oldest_go_first_and_open_cards_last() {
        let t = FileTokens::default();
        let mut items: Vec<Value> = (0..MAX_ITEMS + 50).map(msg).collect();
        items.insert(0, json!({"id": "ask", "kind": "approval", "open": true}));
        let (text, _) = to_disk(&thread(items), &t).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        let kept = v["items"].as_array().unwrap();
        assert_eq!(kept.len(), MAX_ITEMS);
        assert_eq!(
            kept[0]["id"], "ask",
            "an open question outlives older chatter"
        );
        assert_eq!(kept.last().unwrap()["id"], format!("m{}", MAX_ITEMS + 49));
        // By size too.
        let big = "y".repeat(10_000);
        let items: Vec<Value> = (0..100)
            .map(|i| json!({"id": format!("b{i}"), "kind": "assistant", "text": big}))
            .collect();
        let (text, _) = to_disk(&thread(items), &t).unwrap();
        assert!(text.len() <= MAX_BYTES, "{}", text.len());
        let v: Value = serde_json::from_str(&text).unwrap();
        assert!(v["items"].as_array().unwrap().len() < 100);
        assert_eq!(v["items"].as_array().unwrap().last().unwrap()["id"], "b99");
    }

    #[test]
    fn the_file_is_private_and_a_damaged_one_is_moved_aside() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp("private");
        let store = ThreadStore::new(dir.clone());
        let mut tokens = FileTokens::default();
        assert_eq!(store.load(&mut tokens).json, EMPTY, "nothing yet");
        store.save(&thread(vec![msg(1)]), &tokens).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&store.file()), 0o600);
        std::fs::write(store.file(), "{ broken").unwrap();
        let loaded = store.load(&mut tokens);
        assert!(loaded.damaged);
        assert_eq!(loaded.json, EMPTY);
        assert_eq!(
            std::fs::read_to_string(dir.join("thread.json.bad")).unwrap(),
            "{ broken"
        );
        store.save(&thread(vec![msg(2)]), &tokens).unwrap();
        store.clear().unwrap();
        assert!(!store.file().exists());
        store.clear().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_card_shows_a_name_and_two_folders_never_the_path() {
        let mut tokens = FileTokens::default();
        let f = home_file(
            &FileHit {
                path: "/home/asha/Documents/Physics/Revision plan.xlsx".into(),
                size: Some(20_480),
                modified: Some(1_800_000_000),
            },
            &mut tokens,
        );
        assert_eq!(f.name, "Revision plan.xlsx");
        assert_eq!(f.folder, "Documents › Physics");
        assert_eq!(f.size_kb, Some(20));
        assert_eq!(f.modified_unix, Some(1_800_000_000));
        assert_eq!(
            tokens.path(&f.token),
            Some(Path::new("/home/asha/Documents/Physics/Revision plan.xlsx"))
        );
    }

    #[test]
    fn jobs_become_the_rails_jobs_and_are_counted() {
        let view = |state, name: &str| JobView {
            id: uuid::Uuid::new_v4(),
            spec: pikko_ipc::JobSpec {
                name: name.into(),
                what: "w".into(),
                schedule: pikko_ipc::JobSchedule::Manual,
                looks_at: vec![],
                does: String::new(),
                asks_first: vec![],
                never: vec![],
                grant: None,
            },
            builtin: None,
            state,
            step: None,
            of: None,
            status: String::new(),
            last_run_unix: None,
            next_run_unix: None,
            runs_today: 0,
        };
        let jobs: Vec<HomeJob> = [
            view(pikko_ipc::JobState::Running, "a\u{7}"),
            view(pikko_ipc::JobState::Running, "b"),
            view(pikko_ipc::JobState::Waiting, "c"),
            view(pikko_ipc::JobState::Idle, "d"),
            view(pikko_ipc::JobState::Paused, "e"),
        ]
        .iter()
        .map(|v| home_job(v).expect("reads"))
        .collect();
        assert_eq!(jobs[0].name, "a");
        assert_eq!(jobs_running(&jobs), (2, 1));
    }
}
