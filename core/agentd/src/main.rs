//! agentd: serves the assistant over a Unix socket, one JSON line per message.

mod fake;

use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};

use clap::Parser;
use pikko_agent::business::BusinessSetup;
use pikko_agent::business::site::HttpFetcher;
use pikko_agent::clock::Clock;
use pikko_agent::computer::consent::GsettingsAccess;
use pikko_agent::computer::service::{
    ChooserVision, ComputerService, DEFAULT_IDLE_CLOSE, RemoteHelperFactory, VisionSource,
};
use pikko_agent::computer::{ChildLauncher, SystemClock};
use pikko_agent::connectors::Connectors;
use pikko_agent::genapp::Store;
use pikko_agent::generate::{LateChooser, ModelAppGenerator, ModelGenerator};
use pikko_agent::ipc::{Request, Response, wipe};
use pikko_agent::journal::Journal;
use pikko_agent::lock::{FileLock, LockWatch};
use pikko_agent::model::{
    DEFAULT_CLOUD_URL, DEFAULT_LOCAL_URL, ModelChooser, OpenAiCompatClient, SpendTracker,
};
use pikko_agent::paths::{SocketPathError, default_socket};
use pikko_agent::platform::Platform;
use pikko_agent::prefs::Prefs;
use pikko_agent::secrets::{MemoryStore, SecretStore};
use pikko_agent::selfrestart::{self, ExeWatch, InFlight, should_restart};
use pikko_agent::service::{Service, load_device_only};
use pikko_agent::spend_log::CloudLog;
use pikko_agent::tools::files_write;
use pikko_agent::tools::storage::{STAGING_KEEP_DAYS, purge_staging};
use pikko_agent::tools::{default_registry, registry_for};
use pikko_agent::undo::{
    CommandRunner, FallbackUndo, SystemRunner, detect_undo_store, load_file_snapshots,
};
use pikko_agent::updates::{self, GithubLatest, ProcessRunner, Updater, Version};
use pikko_agent::{Executor, Policy};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::{UnixListener, UnixStream};

#[derive(Parser)]
#[command(name = "agentd", version, about = "The Plutos assistant")]
struct Args {
    /// Socket to listen on. Defaults to $XDG_RUNTIME_DIR/pikko/agentd.sock.
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Use pretend system tools and a pretend home folder (for tests).
    #[arg(long)]
    fake_system: bool,
    /// Never use the cloud.
    #[arg(long)]
    device_only: bool,
    /// With --fake-system: cloud requests get a canned answer from a pretend
    /// cloud in this process (test builds only; nothing goes over the network).
    #[arg(long, requires = "fake_system", hide = !cfg!(debug_assertions))]
    fake_cloud: bool,
    /// With --fake-system: a file whose text is the on-device model's answer
    /// to every window-grouping request (test builds only). There is no
    /// on-device model in this release, so without it grouping is refused.
    #[arg(long, requires = "fake_system", hide = !cfg!(debug_assertions))]
    fake_local_groups: Option<PathBuf>,
    /// With --fake-system: alarms and timers come from the real pikko-ringer on
    /// the session bus (test builds only). Without it there are none.
    #[arg(long, requires = "fake_system", hide = !cfg!(debug_assertions))]
    ringer: bool,
    /// With --fake-system: screen looks are answered by a pretend model in this
    /// process, which writes the picture it was given to DIR/last.png (the only
    /// way a screenshot reaches disk; test builds only).
    #[cfg(feature = "test-hooks")]
    #[arg(long, requires = "fake_system", value_name = "DIR")]
    fake_vision_dump: Option<PathBuf>,
    /// The pretend model's answer (test builds only).
    #[cfg(feature = "test-hooks")]
    #[arg(long, requires = "fake_system", value_name = "TEXT")]
    fake_vision_text: Option<String>,
    /// With --fake-system: `do` takes its actions from this JSON file, an array
    /// of `{"tool": ..., "args": {...}}`, one per model call (debug test builds only).
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    #[arg(long, requires = "fake_system", value_name = "FILE")]
    fake_vision_script: Option<PathBuf>,
    /// The pretend model takes this long to answer (test builds only).
    #[cfg(feature = "test-hooks")]
    #[arg(long, requires = "fake_system", value_name = "MS")]
    fake_vision_delay_ms: Option<u64>,
    /// With --fake-vision-script: each action the script plays takes this long
    /// to arrive, a slow model (debug test builds only).
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    #[arg(long, requires = "fake_vision_script", value_name = "MS")]
    fake_vision_step_delay_ms: Option<u64>,
    /// With --fake-system: with "This device only" on, `do` takes its actions
    /// from this file, as --fake-vision-script does for the cloud model, but as
    /// the on-device text model: only the tools it is offered, never a picture
    /// (debug test builds only). --fake-vision-dump dumps what it was shown.
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    #[arg(long, requires = "fake_system", value_name = "FILE")]
    fake_local_script: Option<PathBuf>,
}

/// Settings that could redirect where requests go are honoured in debug builds only.
fn debug_env_or(name: &str, default: &str) -> String {
    if cfg!(debug_assertions) {
        env_or(name, default)
    } else {
        default.to_string()
    }
}

/// How long to wait after a failed accept (the open-file limit) before trying again.
const ACCEPT_RETRY_AFTER: Duration = Duration::from_millis(100);

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// A number from the environment. Unset or empty means `default`. A value
/// `parse` refuses is not used: `default` is, and a plain note says so.
fn number_from_env(
    name: &str,
    raw: Option<&str>,
    parse: fn(&str) -> Option<f64>,
    default: f64,
    wanted: &str,
) -> f64 {
    let (value, note) = checked_number(name, raw, parse, default, wanted);
    if let Some(note) = note {
        eprintln!("{note}");
    }
    value
}

fn checked_number(
    name: &str,
    raw: Option<&str>,
    parse: fn(&str) -> Option<f64>,
    default: f64,
    wanted: &str,
) -> (f64, Option<String>) {
    match raw.filter(|v| !v.is_empty()) {
        None => (default, None),
        Some(text) => match parse(text) {
            Some(v) => (v, None),
            None => (
                default,
                Some(format!(
                    "{name} must be {wanted}, so I'm using the usual {default} instead."
                )),
            ),
        },
    }
}

fn base_dir(var: &str, fallback: &str) -> PathBuf {
    if let Some(d) = std::env::var_os(var).filter(|d| !d.is_empty()) {
        return PathBuf::from(d).join("pikko");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(fallback).join("pikko")
}

fn secret_store() -> Arc<dyn SecretStore> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(pikko_agent::secrets::KeyringStore)
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(pikko_agent::secrets::MacKeychainStore)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Arc::new(MemoryStore::default())
    }
}

/// The session lock: logind on Linux. The Mac's lock isn't watched.
fn system_lock() -> Arc<dyn LockWatch> {
    #[cfg(target_os = "linux")]
    {
        pikko_agent::lock::LogindLock::spawn()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Arc::new(pikko_agent::lock::NeverLocked)
    }
}

/// The alarms and timers of this session. Only Linux has a ringer.
fn session_alarms() -> Option<Arc<Clock>> {
    #[cfg(target_os = "linux")]
    {
        Some(Clock::new(Arc::new(
            pikko_agent::clock::SessionRinger::default(),
        )))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Screen looking for this service. The switch is always read through
/// `gsettings`, in the rig too (R9). The helper is `pikko-input-helper` beside
/// agentd, started with the trusted display from `trusted.env` (R8), and
/// with what `[pap]` in `config_file` asks of it (read once, at start).
fn with_computer(service: Service, args: &Args, config_file: &Path) -> std::io::Result<Service> {
    let _ = args;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/nonexistent"));
    #[allow(unused_mut)]
    let mut idle = DEFAULT_IDLE_CLOSE;
    #[cfg(feature = "test-hooks")]
    if let Some(ms) = std::env::var("PIKKO_CC_IDLE_CLOSE_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        idle = Duration::from_millis(ms);
    }
    #[allow(unused_mut)]
    let mut vision: Arc<dyn VisionSource> =
        Arc::new(ChooserVision(service.chooser.vision_handle()));
    #[cfg(feature = "test-hooks")]
    {
        #[cfg(debug_assertions)]
        let (script, local_script) = (
            args.fake_vision_script.clone(),
            args.fake_local_script.clone(),
        );
        #[cfg(not(debug_assertions))]
        let (script, local_script): (Option<PathBuf>, Option<PathBuf>) = (None, None);
        let looks = || fake::FakeVision {
            dump: args.fake_vision_dump.clone(),
            text: args
                .fake_vision_text
                .clone()
                .unwrap_or_else(|| "(pretend screen description)".into()),
            delay: Duration::from_millis(args.fake_vision_delay_ms.unwrap_or(0)),
        };
        let mut model: Option<Arc<dyn pikko_agent::computer::VisionModel>> = None;
        if args.fake_vision_dump.is_some()
            || args.fake_vision_text.is_some()
            || args.fake_vision_delay_ms.is_some()
            || script.is_some()
        {
            model = Some(match script {
                #[cfg(debug_assertions)]
                Some(file) => match fake::ScriptedVision::load(&file, looks()) {
                    Ok(m) => Arc::new(m.with_step_delay(Duration::from_millis(
                        args.fake_vision_step_delay_ms.unwrap_or(0),
                    ))),
                    Err(words) => return Err(std::io::Error::other(words)),
                },
                _ => Arc::new(looks()),
            });
        }
        // The on-device text model (Task 39), played from its own script.
        let local: Option<Arc<dyn pikko_agent::computer::VisionModel>> = match local_script {
            Some(file) => match fake::ScriptedVision::load(&file, looks()) {
                Ok(m) => Some(Arc::new(m.on_device())),
                Err(words) => {
                    return Err(std::io::Error::other(
                        words.replace("--fake-vision-script", "--fake-local-script"),
                    ));
                }
            },
            None => None,
        };
        if model.is_some() || local.is_some() {
            vision = Arc::new(fake::FakeVisionSource {
                handle: service.chooser.vision_handle(),
                model,
                local,
            });
        }
    }
    let computer = ComputerService::new(
        Arc::new(GsettingsAccess::system()),
        service.lock.clone(),
        service.events.clone(),
        vision,
        Arc::new(RemoteHelperFactory::new(
            ChildLauncher::beside_this_program()?
                // App trees' frames on fd 4: the Linux helper's only.
                .with_pap_fd(cfg!(target_os = "linux")),
            runtime,
        )),
        Arc::new(SystemClock),
        idle,
    );
    // Each session reads `[pap]` again at its start (the text loop, settle,
    // the outline caps); the tiers come from the executor (`with_computer`).
    computer.set_pap_config(config_file.to_path_buf());
    // The apps' rights (Task 24) are the shell's file in the person's own
    // config folder, whichever folder agentd's other files are in: the
    // shell writes it, agentd only reads it, at each session's start.
    computer.set_pap_rights(base_dir("XDG_CONFIG_HOME", ".config").join("pap-rights.toml"));
    Ok(service.with_computer(computer))
}

/// Agent mode is off unless asked for: `PIKKO_AGENT_MODE=1`, or a file named
/// `agent_mode` in agentd's config folder.
fn agent_mode_on(config: &Path) -> bool {
    std::env::var("PIKKO_AGENT_MODE").as_deref() == Ok("1") || config.join("agent_mode").exists()
}

/// Opens the change journal under `dir`, with the notes it made reported.
fn open_journal(dir: PathBuf, home: &Path) -> Option<Arc<Journal>> {
    match Journal::open(dir) {
        Ok(j) => {
            for note in j.open_notes.lock().unwrap().iter() {
                eprintln!("{note}");
            }
            Some(Arc::new(j.with_home(home.to_path_buf())))
        }
        Err(e) => {
            eprintln!("I couldn't open the undo journal, so agent mode stays off: {e}");
            None
        }
    }
}

/// How the business setup reads sites with --fake-system. Debug test builds
/// only: PIKKO_TEST_SITE_ORIGIN (`http://127.0.0.1:PORT`) sends every read to
/// a practice site on this computer.
fn site_fetcher() -> Arc<dyn pikko_agent::business::site::Fetcher> {
    #[cfg(all(feature = "test-hooks", debug_assertions))]
    if let Some(origin) = std::env::var("PIKKO_TEST_SITE_ORIGIN")
        .ok()
        .and_then(|o| pikko_agent::business::site::Url::parse(&o).ok())
    {
        return Arc::new(HttpFetcher::with_test_origin(origin));
    }
    Arc::new(HttpFetcher::new())
}

/// The service, and the staging folder to tidy (if any).
fn build_service(args: &Args, socket: &Path) -> std::io::Result<(Service, Option<PathBuf>)> {
    let cap = number_from_env(
        "PIKKO_MONTHLY_CAP_USD",
        std::env::var("PIKKO_MONTHLY_CAP_USD").ok().as_deref(),
        pikko_agent::prefs::parse_cap,
        5.0,
        "a number from 0 to 1000 (dollars)",
    );
    let local = Arc::new(OpenAiCompatClient::local(
        env_or("PIKKO_LOCAL_URL", DEFAULT_LOCAL_URL),
        &env_or("PIKKO_LOCAL_MODEL", "llama3.2:3b"),
    ));
    let cloud_url = debug_env_or("PIKKO_CLOUD_URL", DEFAULT_CLOUD_URL);
    let cloud_model = env_or("PIKKO_CLOUD_MODEL", pikko_agent::model::DEFAULT_CLOUD_MODEL);
    let fallback_price = number_from_env(
        "PIKKO_FALLBACK_USD_PER_TOKEN",
        std::env::var("PIKKO_FALLBACK_USD_PER_TOKEN")
            .ok()
            .as_deref(),
        pikko_agent::prefs::parse_fallback_price,
        pikko_agent::model::DEFAULT_FALLBACK_USD_PER_TOKEN,
        "a number of 0 or more (dollars)",
    );

    if args.fake_system {
        let base = socket
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let home = base.join("fake-home");
        let staging = base.join("staging");
        fake::seed_home(&home)?;
        let runner: Arc<dyn CommandRunner> = Arc::new(fake::FakeSystem);
        let fake_home = home.clone();
        let home_for_files = home.clone();
        let mut registry = registry_for(
            Platform::Linux,
            runner.clone(),
            staging.clone(),
            Some(home.clone()),
        );
        let late = LateChooser::new();
        let journal = if agent_mode_on(&base) {
            open_journal(base.join("journal"), &home)
        } else {
            None
        };
        if let Some(j) = &journal {
            files_write::register(
                &mut registry,
                j.clone(),
                files_write::Grant::for_home(&home, j.dir()),
            );
        }
        pikko_agent::business::tool::register(&mut registry, home.clone());
        pikko_agent::tools::docs::register(
            &mut registry,
            Arc::new(ModelGenerator::new(late.clone())),
            home,
            runner.clone(),
        );
        pikko_agent::tools::media::register(&mut registry, Arc::new(fake::FakeMedia));
        let clock = session_alarms().filter(|_| args.ringer && cfg!(debug_assertions));
        if let Some(clock) = &clock {
            pikko_agent::tools::clock::register(&mut registry, clock);
        }
        let made = Arc::new(
            Store::new(base.join("fake-home/.local/share/pikko/apps"))
                .with_launchers(base.join("fake-home/.local/share/applications")),
        );
        pikko_agent::tools::apps_made::register(
            &mut registry,
            Arc::new(ModelAppGenerator::new(late.clone())),
            made.clone(),
            staging.clone(),
        );
        let staging_for_history = staging.clone();
        // The pretend system answers in the Linux formats on every machine.
        let mut undo = FallbackUndo::new(staging)
            .with_platform(Platform::Linux)
            .with_runner(runner)
            .with_made_apps(made.clone())
            .with_file_roots_fn(Arc::new(move || {
                pikko_agent::tools::storage::cleanup_roots_for(Platform::Linux, &fake_home)
            }));
        if let Some(j) = &journal {
            undo = undo.with_journal(j.clone());
        }
        let prefs_path = base.join("prefs.toml");
        let (saved, _) = Prefs::load(&prefs_path);
        let chooser = ModelChooser::new(
            Arc::new(fake::FakeLocal),
            cloud_url,
            saved.cloud_model.clone(),
            Arc::new(MemoryStore::default()),
            Arc::new(SpendTracker::new(saved.spend_cap_usd)),
        );
        let chooser = if args.fake_cloud && cfg!(debug_assertions) {
            chooser.with_cloud_client(Arc::new(fake::FakeCloud))
        } else {
            chooser.set_device_only(true);
            chooser
        };
        let chooser = chooser.with_config_file(base.join("config.toml"));
        let app_undo = Arc::new(pikko_agent::undo::AppUndoSlot::default());
        let undo =
            pikko_agent::undo::RoutedUndo::staging(Box::new(undo)).with_app_undo(app_undo.clone());
        let connector_tools = registry.connector_tools();
        let executor = Executor::new(Policy::defaults(), registry, Box::new(undo))
            .with_app_undo(app_undo)
            .with_settings_log(pikko_agent::settings_log::SettingsLog::new(
                base.join("settings_history.json"),
            ));
        executor.load_history(load_file_snapshots(&staging_for_history));
        if let Some(notice) = executor.load_settings_history() {
            eprintln!("{notice}");
        }
        // The pretend lock screen: locked while this file exists.
        let lock = Arc::new(FileLock::new(base.join("fake-locked")));
        // A test may move the date (PIKKO_TEST_NOW_FILE, debug builds only).
        let job_clock: Arc<dyn pikko_agent::standing::Clock> = match fake::FileClock::from_env() {
            Some(c) => Arc::new(c),
            None => Arc::new(pikko_agent::standing::SystemClock),
        };
        let mut service = Service::new(executor, chooser, lock)
            .with_made_apps(made)
            .with_jobs(pikko_agent::standing::JobManager::open(
                base.join("jobs.json"),
                job_clock.clone(),
            ))
            .with_repeats(pikko_agent::repeats::Repeats::open(
                base.join("repeats.json"),
                job_clock,
            ))
            .with_prefs_file(prefs_path)
            .with_cloud_log(CloudLog::load(&base.join("cloud-log.json")));
        service.files_home = Some(home_for_files);
        service = service.with_business(Arc::new(BusinessSetup::new(site_fetcher())));
        service.clock = clock;
        service = service.with_connectors(Arc::new(Connectors::open(
            &base,
            Arc::new(MemoryStore::default()),
            connector_tools,
        )));
        if let Some(j) = journal {
            service = service.with_journal(j);
        }
        late.set(service.chooser.clone());
        if let Some(file) = args
            .fake_local_groups
            .as_ref()
            .filter(|_| cfg!(debug_assertions))
        {
            service = service.with_group_model(Arc::new(fake::ScriptedLocal(
                std::fs::read_to_string(file)?,
            )));
        }
        return Ok((
            with_computer(service, args, &base.join("config.toml"))?,
            None,
        ));
    }

    let config = base_dir("XDG_CONFIG_HOME", ".config");
    let data = base_dir("XDG_DATA_HOME", ".local/share");
    let policy_path = config.join("policy.toml");
    let (policy, notice) = pikko_agent::tier::load_policy(&policy_path);
    if let Some(n) = notice {
        eprintln!("{n}");
    }
    let staging = data.join("staging");
    let mut registry = default_registry(Arc::new(SystemRunner), staging.clone());
    let clock = session_alarms();
    if let Some(clock) = &clock {
        pikko_agent::tools::clock::register(&mut registry, clock);
    }
    let home_dir = std::env::var_os("HOME").map(PathBuf::from);
    let late = LateChooser::new();
    let journal = match (agent_mode_on(&config), home_dir.clone()) {
        (true, Some(home)) => {
            // Mac: under Application Support, as the design says.
            let dir = if cfg!(target_os = "macos") && std::env::var_os("XDG_DATA_HOME").is_none() {
                home.join("Library/Application Support/pikko/journal")
            } else {
                data.join("journal")
            };
            open_journal(dir, &home)
        }
        _ => None,
    };
    if let (Some(j), Some(home)) = (&journal, home_dir.as_deref()) {
        files_write::register(
            &mut registry,
            j.clone(),
            files_write::Grant::for_home(home, j.dir()),
        );
    }
    // ~/.local/share/pikko/apps, with launchers in ~/.local/share/applications.
    let made = Arc::new(
        Store::new(data.join("apps")).with_launchers(
            data.parent()
                .map(|d| d.join("applications"))
                .unwrap_or_else(|| data.join("applications")),
        ),
    );
    pikko_agent::tools::apps_made::register(
        &mut registry,
        Arc::new(ModelAppGenerator::new(late.clone())),
        made.clone(),
        staging.clone(),
    );
    // Apps from Ubuntu, the Snap Store and Flathub, through the helper process.
    let app_sources: Arc<dyn pikko_agent::appsrc_runner::AppSourceRunner> =
        Arc::new(pikko_agent::appsrc_runner::HelperRunner::new());
    pikko_agent::tools::apps_install::register(&mut registry, app_sources.clone());
    if let Some(home) = home_dir.clone() {
        pikko_agent::business::tool::register(&mut registry, home.clone());
        pikko_agent::tools::docs::register(
            &mut registry,
            Arc::new(ModelGenerator::new(late.clone())),
            home,
            Arc::new(SystemRunner),
        );
    }
    let roots: pikko_agent::undo::RootsFn = Arc::new(move || {
        home_dir
            .as_deref()
            .map(pikko_agent::tools::storage::cleanup_roots)
            .unwrap_or_default()
    });
    let app_undo = Arc::new(pikko_agent::undo::AppUndoSlot::default());
    let undo = detect_undo_store(
        staging.clone(),
        roots,
        Some(made.clone()),
        Some(app_sources),
        journal.clone(),
        app_undo.clone(),
    );
    // The saved choices win. Before any are saved, the environment's cap and
    // model (or the usual ones) are what the daemon starts with.
    let prefs_path = config.join("prefs.toml");
    let (mut prefs, note) = Prefs::load(&prefs_path);
    if let Some(n) = note {
        eprintln!("{n}");
    }
    if !prefs_path.exists() {
        prefs.spend_cap_usd = cap;
        prefs.cloud_model = cloud_model.clone();
    }
    let chooser = ModelChooser::new(
        local,
        cloud_url,
        prefs.cloud_model.clone(),
        secret_store(),
        Arc::new(SpendTracker::with_file(
            prefs.spend_cap_usd,
            data.join("spend.json"),
        )),
    );
    let chooser = chooser
        .with_fallback_price(fallback_price)
        .with_config_file(config.join("config.toml"));
    // A saved cap beats the PIKKO_MONTHLY_CAP_USD default.
    let cap_path = data.join("cap_usd");
    if !prefs_path.exists()
        && let Some(saved) = pikko_agent::service::load_cap(&cap_path)
    {
        chooser.spend().set_cap(saved);
    }
    let device_only_path = data.join("device_only");
    chooser.set_device_only(args.device_only || load_device_only(&device_only_path));
    let connectors = Arc::new(Connectors::open(
        &data,
        secret_store(),
        registry.connector_tools(),
    ));
    let executor = Executor::new(policy, registry, undo)
        .with_app_undo(app_undo)
        .with_settings_log(pikko_agent::settings_log::SettingsLog::new(
            data.join("settings_history.json"),
        ));
    executor.load_history(load_file_snapshots(&staging));
    if let Some(notice) = executor.load_settings_history() {
        eprintln!("{notice}");
    }
    let service = Service {
        policy_path: Some(policy_path),
        device_only_path: Some(device_only_path),
        files_home: std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from),
        cap_path: Some(cap_path),
        clock,
        jobs: pikko_agent::standing::JobManager::open(
            data.join("jobs.json"),
            Arc::new(pikko_agent::standing::SystemClock),
        ),
        ..Service::new(executor, chooser, system_lock()).with_made_apps(made)
    }
    // ~/.local/share/pikko/repeats.json: suggestions for repeated jobs, kept
    // on this computer only.
    .with_repeats(pikko_agent::repeats::Repeats::open(
        data.join("repeats.json"),
        Arc::new(pikko_agent::standing::SystemClock),
    ))
    .with_prefs(prefs, Some(prefs_path))
    .with_never_show_file(config.join("never-show.toml"))
    .with_cloud_log(CloudLog::load(&data.join("cloud-log.json")))
    .with_connectors(connectors)
    .with_business(Arc::new(BusinessSetup::new(Arc::new(HttpFetcher::new()))));
    let service = match journal {
        Some(j) => service.with_journal(j),
        None => service,
    };
    late.set(service.chooser.clone());
    Ok((
        with_computer(service, args, &config.join("config.toml"))?,
        Some(staging),
    ))
}

/// The bytes one request line may take.
const LINE_LIMIT: usize = pikko_agent::ipc::MAX_REQUEST_LINE_BYTES;

/// What reading one request line gave.
#[derive(Debug, PartialEq, Eq)]
enum Line {
    /// A whole line is in the buffer.
    Got,
    /// The line was longer than [`LINE_LIMIT`]: it has been read to its end
    /// and thrown away, so the next line starts clean.
    TooLong,
    /// The client went away, or sent what isn't text.
    Gone,
}

const TOO_LONG: &str = "That request is too long.";

/// Reads one request line into `line`. A line that fills the byte budget
/// without ending is skipped up to its new line, so what is left of it is
/// never read as a second request.
async fn read_request_line<R: AsyncRead + Unpin>(
    reader: &mut BufReader<Wipeable<tokio::io::Take<R>>>,
    line: &mut String,
) -> Line {
    let read = reader.read_line(line).await;
    let full = reader.get_ref().inner.limit() == 0 && !line.ends_with('\n');
    match read {
        Ok(0) => return Line::Gone,
        Err(_) if !full => return Line::Gone,
        _ => {}
    }
    if !full {
        return Line::Got;
    }
    wipe(std::mem::take(line));
    let mut skipped = Vec::new();
    loop {
        reader.get_mut().inner.set_limit(LINE_LIMIT as u64);
        skipped.clear();
        match reader.read_until(b'\n', &mut skipped).await {
            Ok(0) | Err(_) => return Line::Gone,
            Ok(_) if skipped.last() == Some(&b'\n') => return Line::TooLong,
            Ok(_) => {}
        }
    }
}

/// The connection's reader under its `BufReader`: the socket, with each
/// request's byte budget. Asked to ([`wipe_buffered`]), it gives zeros
/// once, then the bytes that were waiting behind the wiped line, then the
/// socket again: that is how the `BufReader`'s own buffer, which a cloud
/// key passed through, is overwritten.
struct Wipeable<R> {
    inner: R,
    zeros: bool,
    replay: Vec<u8>,
}

impl<R: AsyncRead + Unpin> AsyncRead for Wipeable<R> {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let me = self.get_mut();
        if std::mem::take(&mut me.zeros) {
            let n = buf.remaining();
            buf.initialize_unfilled().fill(0);
            buf.advance(n);
            return std::task::Poll::Ready(Ok(()));
        }
        if !me.replay.is_empty() {
            let n = me.replay.len().min(buf.remaining());
            buf.put_slice(&me.replay[..n]);
            me.replay.drain(..n);
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut me.inner).poll_read(cx, buf)
    }
}

/// Overwrites everything `reader` buffered (a line that carried a cloud
/// key went through it) with zeros. Bytes already waiting behind that line
/// (a client that sent its next request at once) are kept and read next.
async fn wipe_buffered<R: AsyncRead + Unpin>(reader: &mut BufReader<Wipeable<R>>) {
    let waiting = reader.buffer().to_vec();
    reader.consume(waiting.len());
    reader.get_mut().zeros = true;
    if let Ok(zeros) = reader.fill_buf().await {
        let n = zeros.len();
        reader.consume(n);
    }
    reader.get_mut().zeros = false;
    reader.get_mut().replay = waiting;
}

async fn serve_connection(service: Arc<Service>, in_flight: Arc<AtomicUsize>, stream: UnixStream) {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(Wipeable {
        inner: read.take(LINE_LIMIT as u64),
        zeros: false,
        replay: Vec::new(),
    });
    loop {
        // Room for the longest line up front, so the line is never moved
        // (a move would leave a copy of a cloud key behind, unwiped).
        let mut line = String::with_capacity(LINE_LIMIT);
        match read_request_line(&mut reader, &mut line).await {
            Line::Got => {}
            Line::Gone => return,
            Line::TooLong => {
                let said = Response::Error {
                    message: TOO_LONG.into(),
                };
                if write_line(&mut write, &said).await.is_err() {
                    return;
                }
                reader.get_mut().inner.set_limit(LINE_LIMIT as u64);
                continue;
            }
        }
        let request = serde_json::from_str::<Request>(line.trim());
        // The line a cloud key arrived in is wiped at once, and so is the
        // reader's buffer it passed through; the key itself is wiped when
        // the request is done with it.
        if let Ok(Request::SetCloudKey { .. } | Request::ConnectorAdd { token: Some(_), .. }) =
            request
        {
            wipe(std::mem::take(&mut line));
            wipe_buffered(&mut reader).await;
        }
        if let Ok(Request::Subscribe) = request {
            // From here on the connection only carries events. It never
            // counts as in flight: an open subscriber must not hold back a
            // restart, and the client reconnects after one.
            // Whatever it sends is only read to notice it hang up, so it has
            // no byte budget: running out of one would end the subscription.
            reader.get_mut().inner.set_limit(u64::MAX);
            serve_subscriber(&service, &mut reader, &mut write).await;
            return;
        }
        // In flight from the moment a full line arrives until the answer is
        // written, so a restart never cuts a reply short.
        let busy = InFlight::enter(&in_flight);
        let response = match request {
            Ok(req @ Request::Ask { stream: true, .. }) => {
                match handle_streaming(&service, req, &mut write).await {
                    Some(r) => r,
                    None => return, // the client went away
                }
            }
            Ok(req) => service.handle(req).await,
            Err(_) => Response::Error {
                message: "I didn't understand that request.".into(),
            },
        };
        if write_line(&mut write, &response).await.is_err() {
            return;
        }
        drop(busy);
        // Allow the next request on this connection its own byte budget.
        reader.get_mut().inner.set_limit(LINE_LIMIT as u64);
    }
}

/// Writes the current `Status`, then every event as it happens, until the
/// client hangs up or a write fails. A subscriber that fell behind gets a
/// fresh `Status` in place of the events it missed. Anything the client sends
/// meanwhile is read only to notice when it goes away.
async fn serve_subscriber<R, W>(service: &Service, reader: &mut R, write: &mut W)
where
    R: AsyncReadExt + Unpin,
    W: AsyncWriteExt + Unpin,
{
    // Subscribe before reading the state, so nothing that happens in between is missed.
    let mut rx = service.events.subscribe();
    let first = Response::Status(service.status().await);
    if write_line(write, &first).await.is_err() {
        return;
    }
    let mut scratch = [0u8; 1024];
    loop {
        // Both branches are cancel-safe; the slower work happens after the select.
        let next = tokio::select! {
            next = rx.recv() => next,
            read = reader.read(&mut scratch) => match read {
                Ok(0) | Err(_) => return, // the client went away
                Ok(_) => continue,
            },
        };
        if matches!(&next, Ok(r) if service.withholds(r)) {
            continue;
        }
        let Some(line) = service.event_line(next).await else {
            return;
        };
        if write_line(write, &line).await.is_err() {
            return;
        }
    }
}

async fn write_line<W: AsyncWriteExt + Unpin>(
    write: &mut W,
    resp: &Response,
) -> std::io::Result<()> {
    let mut out = serde_json::to_string(resp).map_err(std::io::Error::other)?;
    out.push('\n');
    write.write_all(out.as_bytes()).await
}

/// Handles a streamed ask: progress lines are written as they happen, always
/// before the final reply, which is returned for the caller to write. The ask
/// always runs to the end, even if the client stops reading, so a change is
/// never cut off half way; `None` means the client went away.
async fn handle_streaming<W: AsyncWriteExt + Unpin>(
    service: &Service,
    req: Request,
    write: &mut W,
) -> Option<Response> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Response>();
    let progress = move |r: Response| {
        let _ = tx.send(r);
    };
    let handling = service.handle_with(req, &progress);
    tokio::pin!(handling);
    let mut gone = false;
    let response = loop {
        tokio::select! {
            biased;
            Some(event) = rx.recv() => {
                if !gone && write_line(write, &event).await.is_err() {
                    gone = true;
                }
            }
            response = &mut handling => break response,
        }
    };
    while let Ok(event) = rx.try_recv() {
        if !gone && write_line(write, &event).await.is_err() {
            gone = true;
        }
    }
    (!gone).then_some(response)
}

fn bind(socket: &Path) -> std::io::Result<UnixListener> {
    if let Some(dir) = socket.parent().filter(|d| !d.as_os_str().is_empty()) {
        // Only a folder this daemon creates is locked down; an existing one
        // (like /tmp) is never touched.
        let created = !dir.exists();
        std::fs::create_dir_all(dir)?;
        if created {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    if let Ok(meta) = std::fs::symlink_metadata(socket) {
        // Only clear out an old socket, never some other kind of file.
        if !meta.file_type().is_socket() {
            return Err(std::io::Error::other(
                "something else is already at the socket path",
            ));
        }
        if std::os::unix::net::UnixStream::connect(socket).is_ok() {
            return Err(std::io::Error::other(
                "the assistant is already running, so I won't take over its socket",
            ));
        }
        std::fs::remove_file(socket)?;
    }
    let listener = bind_private(socket)?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Binds the socket so that no other user can ever reach it, not even for a
/// moment: it is born in a new folder beside its path that only this user can
/// enter, made 0600 there, and only then linked into place. The umask is
/// never touched: it is the whole process's, so changing it around the bind
/// gave files other threads made meanwhile the wrong mode.
fn bind_private(socket: &Path) -> std::io::Result<UnixListener> {
    bind_private_with(socket, |at: &Path| UnixListener::bind(at))
}

fn bind_private_with(
    socket: &Path,
    bind: impl FnOnce(&Path) -> std::io::Result<UnixListener>,
) -> std::io::Result<UnixListener> {
    let parent = socket
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // Beside the socket, so the link below stays on one filesystem.
    let nest = Nest::new(parent)?;
    let inner = nest.0.join("s");
    let listener = bind(&inner)?;
    std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o600))?;
    // A link, not a rename: it never replaces whatever is at the path (a
    // second daemon starting at the same moment fails instead).
    std::fs::hard_link(&inner, socket)?;
    Ok(listener)
}

/// A folder only this user can enter, removed with what is in it on drop.
struct Nest(PathBuf);

impl Nest {
    fn new(parent: &Path) -> std::io::Result<Nest> {
        use std::os::unix::fs::DirBuilderExt;
        let mut n = 0u32;
        loop {
            let path = parent.join(format!(".agentd-bind-{}-{n}", std::process::id()));
            // The umask can only take bits away from 0700, never add them.
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    let nest = Nest(path);
                    // Back to 0700, in case the umask took the owner's own.
                    std::fs::set_permissions(&nest.0, std::fs::Permissions::from_mode(0o700))?;
                    return Ok(nest);
                }
                // Left by an earlier run with the same pid, or someone
                // else's: never used, a new name is tried.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 16 => n += 1,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Nest {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("s"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    // No core file: a crash must not leave a picture of the screen (a look,
    // or an approval card's, Task 36) on disk. The limit is inherited across
    // fork and exec, so the input helper and the label reader have it too.
    // (Not PR_SET_DUMPABLE: exec resets it, and it hides agentd's memory
    // use from pikko-mem.)
    // SAFETY: setrlimit reads a plain struct that outlives the call.
    unsafe {
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        libc::setrlimit(libc::RLIMIT_CORE, &none);
    }
    // Note the program file before the socket exists: anything that sees the
    // socket may already be replacing the file (an upgrade, or the restart
    // test), and a stamp taken after that would never see a change.
    let mut exe_watch = ExeWatch::current();
    let args = Args::parse();
    if args.fake_cloud && !cfg!(debug_assertions) {
        eprintln!("--fake-cloud is only available in test builds.");
        return std::process::ExitCode::from(2);
    }
    if args.fake_local_groups.is_some() && !cfg!(debug_assertions) {
        eprintln!("--fake-local-groups is only available in test builds.");
        return std::process::ExitCode::from(2);
    }
    let socket = match args.socket.clone().map(Ok).unwrap_or_else(default_socket) {
        Ok(s) => s,
        Err(SocketPathError::NotFound) => {
            eprintln!("I couldn't find where to listen. Use --socket to tell me.");
            return std::process::ExitCode::from(1);
        }
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::from(1);
        }
    };
    let listener = match bind(&socket) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("I couldn't start listening: {e}");
            return std::process::ExitCode::from(1);
        }
    };

    let (service, staging) = match build_service(&args, &socket) {
        Ok((s, staging)) => (Arc::new(s), staging),
        Err(e) => {
            eprintln!("I couldn't get ready: {e}");
            return std::process::ExitCode::from(1);
        }
    };
    // Standing jobs run on their clock. The pretend system (tests) starts
    // no scheduler unless a test build is told to, so the event streams the
    // tests count stay as they were.
    let schedule_jobs = !args.fake_system
        || (cfg!(feature = "test-hooks") && std::env::var("PIKKO_TEST_JOBS").as_deref() == Ok("1"))
        || (cfg!(debug_assertions) && std::env::var("PIKKO_TEST_AGENT_JOBS").as_deref() == Ok("1"));
    if schedule_jobs {
        pikko_agent::standing::spawn_scheduler(service.clone());
    }
    // Mac: agentd keeps the Homebrew install up to date (Ubuntu uses
    // unattended-upgrades instead).
    let upgrading = Arc::new(AtomicBool::new(false));
    if Platform::current() == Platform::Mac && !args.fake_system {
        start_mac_updater(upgrading.clone());
    }
    let in_flight = Arc::new(AtomicUsize::new(0));
    let check_ms: u64 = debug_env_or("PIKKO_RESTART_CHECK_MS", "")
        .parse()
        .unwrap_or(selfrestart::CHECK_EVERY.as_millis() as u64);
    let mut restart_check = tokio::time::interval(Duration::from_millis(check_ms.max(1)));
    let mut terminate =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
    // Removes moved-aside items older than a week, at start and then daily.
    let mut daily = tokio::time::interval(std::time::Duration::from_secs(24 * 3600));
    // Approvals nobody answered are announced as expired once their time is up.
    let mut expiry = tokio::time::interval(Duration::from_secs(30));
    let mut exit = std::process::ExitCode::SUCCESS;
    loop {
        tokio::select! {
            _ = expiry.tick() => {
                service.executor.sweep_expired();
                if let Some(computer) = &service.computer {
                    computer.sweep_expired();
                }
            }
            _ = daily.tick() => {
                if service.journal.is_some() {
                    let svc = service.clone();
                    tokio::task::spawn_blocking(move || svc.sweep_journal());
                }
                if let Some(dir) = staging.clone() {
                    tokio::task::spawn_blocking(move || {
                        let week = std::time::Duration::from_secs(STAGING_KEEP_DAYS * 86_400);
                        if let Err(e) = purge_staging(&dir, week) {
                            eprintln!("I couldn't tidy the recoverable area: {e}");
                        }
                    });
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        tokio::spawn(serve_connection(service.clone(), in_flight.clone(), stream));
                    }
                    // Out of open files or memory: the connection stays queued
                    // and the next accept fails at once, so wait a moment
                    // instead of using a whole CPU core until some close.
                    Err(_) => tokio::time::sleep(ACCEPT_RETRY_AFTER).await,
                }
            }
            _ = restart_check.tick() => {
                let Some(watch) = exe_watch.as_mut() else { continue };
                let Some(replaced_for) = watch.replaced_for(Instant::now()) else { continue };
                if should_restart(
                    replaced_for,
                    in_flight.load(SeqCst),
                    service.executor.pending_count(),
                    upgrading.load(SeqCst),
                ) {
                    eprintln!("A new version of agentd was installed; restarting to use it.");
                    // Not 0, so even a unit with Restart=on-failure starts it again.
                    exit = std::process::ExitCode::from(selfrestart::RESTART_EXIT_CODE);
                    break;
                }
            }
            _ = tokio::signal::ctrl_c() => break,
            _ = terminate.recv() => break,
        }
    }
    let _ = std::fs::remove_file(&socket);
    exit
}

fn start_mac_updater(upgrading: Arc<AtomicBool>) {
    let (Some(settings), Some(status)) = (updates::settings_path(), updates::status_path()) else {
        eprintln!("Automatic updates are unavailable: I couldn't find the home folder.");
        return;
    };
    // Only an agentd that Homebrew installed updates itself, and through the
    // Homebrew that installed it (a Mac can have both /opt/homebrew and
    // /usr/local): the canonical path (Cellar) first, then the path as run.
    let exe = std::env::current_exe().ok();
    let candidates = exe
        .iter()
        .flat_map(|e| [std::fs::canonicalize(e).ok(), Some(e.clone())])
        .flatten();
    let Some(brew) = candidates
        .filter_map(|e| updates::brew_for_exe(&e))
        .find(|b| b.exists())
    else {
        eprintln!("Automatic updates are off: this agentd wasn't installed by Homebrew.");
        return;
    };
    let current = Version::current();
    let url = debug_env_or("PIKKO_RELEASES_URL", updates::LATEST_RELEASE_URL);
    let source = match GithubLatest::new(url, &current.to_string()) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("Automatic updates are unavailable: {e}");
            return;
        }
    };
    let updater = Updater {
        current,
        settings,
        status,
        source,
        runner: Arc::new(ProcessRunner),
        brew: Some(brew),
        upgrading,
    };
    tokio::spawn(updater.run_forever());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Final review (core m3): after a cloud key's line the reader's own
    /// buffer is overwritten, and a request already waiting behind it is
    /// still read whole, then the socket again.
    #[tokio::test]
    async fn the_buffer_a_cloud_key_passed_through_is_wiped() {
        let (a, mut b) = tokio::io::duplex(4096);
        let mut reader = BufReader::with_capacity(
            256,
            Wipeable {
                inner: a.take(LINE_LIMIT as u64),
                zeros: false,
                replay: Vec::new(),
            },
        );
        b.write_all(b"{\"type\":\"set_cloud_key\",\"key\":\"sk-secret\"}\n{\"type\":\"status\"}\n")
            .await
            .unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        assert!(line.contains("sk-secret"));
        wipe_buffered(&mut reader).await;
        // What the BufReader holds now: zeros, then (once read) the next line.
        let mut next = String::new();
        reader.read_line(&mut next).await.unwrap();
        assert_eq!(next, "{\"type\":\"status\"}\n");
        b.write_all(b"{\"type\":\"history\"}\n").await.unwrap();
        let mut last = String::new();
        reader.read_line(&mut last).await.unwrap();
        assert_eq!(last, "{\"type\":\"history\"}\n");
    }

    fn limited(
        a: tokio::io::DuplexStream,
    ) -> BufReader<Wipeable<tokio::io::Take<tokio::io::DuplexStream>>> {
        BufReader::new(Wipeable {
            inner: a.take(LINE_LIMIT as u64),
            zeros: false,
            replay: Vec::new(),
        })
    }

    #[tokio::test]
    async fn a_line_over_the_limit_is_one_error_and_the_next_line_is_clean() {
        let (a, mut b) = tokio::io::duplex(1 << 20);
        let mut reader = limited(a);
        let mut long = vec![b'x'; 3 * LINE_LIMIT / 2];
        long.push(b'\n');
        b.write_all(&long).await.unwrap();
        b.write_all(b"{\"type\":\"status\"}\n").await.unwrap();
        let mut line = String::new();
        assert_eq!(
            read_request_line(&mut reader, &mut line).await,
            Line::TooLong
        );
        assert!(line.is_empty());
        reader.get_mut().inner.set_limit(LINE_LIMIT as u64);
        assert_eq!(read_request_line(&mut reader, &mut line).await, Line::Got);
        assert_eq!(line, "{\"type\":\"status\"}\n");
        // A line of exactly the limit, new line included, is still fine.
        reader.get_mut().inner.set_limit(LINE_LIMIT as u64);
        let mut exact = vec![b'y'; LINE_LIMIT - 1];
        exact.push(b'\n');
        b.write_all(&exact).await.unwrap();
        let mut line = String::new();
        assert_eq!(read_request_line(&mut reader, &mut line).await, Line::Got);
        assert_eq!(line.len(), LINE_LIMIT);
        // A cut inside a Tamil letter is still just "too long".
        reader.get_mut().inner.set_limit(LINE_LIMIT as u64);
        let mut tamil = "அ".repeat(LINE_LIMIT / 3 + 5).into_bytes();
        tamil.push(b'\n');
        b.write_all(&tamil).await.unwrap();
        let mut line = String::new();
        assert_eq!(
            read_request_line(&mut reader, &mut line).await,
            Line::TooLong
        );
    }

    #[tokio::test]
    async fn wiping_fills_the_whole_buffer_with_zeros() {
        let (a, mut b) = tokio::io::duplex(4096);
        let mut reader = BufReader::with_capacity(
            64,
            Wipeable {
                inner: a.take(LINE_LIMIT as u64),
                zeros: false,
                replay: Vec::new(),
            },
        );
        b.write_all(b"secret\n").await.unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        // The wipe's own read: a whole buffer of zeros.
        reader.get_mut().zeros = true;
        let got = reader.fill_buf().await.unwrap().to_vec();
        assert_eq!(got, vec![0u8; 64]);
    }

    /// The process umask, read without changing it: the bits a new folder,
    /// asked for with every bit set, comes out without. (Not from /proc: macOS
    /// has none.)
    fn process_umask() -> u32 {
        use std::os::unix::fs::DirBuilderExt;
        let dir = tempfile::tempdir().unwrap();
        let probe = dir.path().join("probe");
        std::fs::DirBuilder::new()
            .mode(0o777)
            .create(&probe)
            .unwrap();
        0o777 & !std::fs::metadata(&probe).unwrap().permissions().mode()
    }

    /// The umask is the whole process's, so a bind that changes
    /// it, even briefly, gives a file another thread makes at that moment the
    /// wrong mode. The bind is run inside a seam, so "at that moment" is
    /// certain, not a race the test might miss.
    #[tokio::test]
    async fn binding_leaves_the_process_umask_alone() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let outside = process_umask();
        let other = dir.path().join("made-by-another-thread");
        let listener = bind_private_with(&socket, |at| {
            assert_eq!(
                process_umask(),
                outside,
                "the umask is the same during the bind"
            );
            let made = other.clone();
            std::thread::spawn(move || {
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o666)
                    .open(&made)
                    .unwrap();
            })
            .join()
            .unwrap();
            UnixListener::bind(at)
        })
        .unwrap();
        let mode = std::fs::metadata(&other).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode,
            0o666 & !outside,
            "another thread's file got its usual mode"
        );
        assert_eq!(process_umask(), outside);
        drop(listener);
    }

    /// While the socket is being made, nobody else can reach it: it is born in
    /// a folder only this user can enter, and the final path only appears once
    /// the socket is 0600.
    #[tokio::test]
    async fn the_socket_is_unreachable_until_it_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let listener = bind_private_with(&socket, |at| {
            assert!(!socket.exists(), "nothing is at the final path yet");
            let nest = at.parent().unwrap();
            assert_ne!(nest, dir.path(), "born in a folder of its own");
            let meta = std::fs::metadata(nest).unwrap();
            use std::os::unix::fs::MetadataExt;
            assert_eq!(meta.permissions().mode() & 0o777, 0o700);
            assert_eq!(meta.uid(), unsafe { libc::geteuid() });
            UnixListener::bind(at)
        })
        .unwrap();
        let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            left,
            vec![std::ffi::OsString::from("s.sock")],
            "the folder is gone"
        );
        UnixStream::connect(&socket).await.unwrap();
        let (_stream, _) = listener.accept().await.unwrap();
    }

    /// An existing socket is never replaced: a second daemon starting at the
    /// same moment fails instead of taking over the path.
    #[tokio::test]
    async fn a_socket_already_there_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let _first = bind_private(&socket).unwrap();
        assert!(bind_private(&socket).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    const WIDE_UMASK_CHILD: &str = "AGENTD_TEST_WIDE_UMASK_DIR";

    /// Even under a wide-open umask the socket ends up 0600. Setting the umask
    /// is itself process-wide, so that part runs in a child test process.
    #[tokio::test]
    async fn the_socket_is_private_even_with_a_wide_open_umask() {
        if let Some(dir) = std::env::var_os(WIDE_UMASK_CHILD) {
            let socket = PathBuf::from(dir).join("s.sock");
            // SAFETY: umask only changes this (child) process's mask.
            unsafe { libc::umask(0) };
            let listener = bind_private(&socket).unwrap();
            let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            assert_eq!(process_umask(), 0, "the umask is put back");
            drop(listener);
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::the_socket_is_private_even_with_a_wide_open_umask",
                "--test-threads=1",
            ])
            .env(WIDE_UMASK_CHILD, dir.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn a_number_from_the_environment_is_checked_before_it_is_used() {
        let cap = pikko_agent::prefs::parse_cap;
        for (raw, want) in [
            (None, 5.0),
            (Some(""), 5.0),
            (Some("20"), 20.0),
            (Some("0"), 0.0),
            (Some("abc"), 5.0),
            (Some("nan"), 5.0),
            (Some("inf"), 5.0),
            (Some("-1"), 5.0),
            (Some("1001"), 5.0),
            (Some("1e9"), 5.0),
        ] {
            let (got, note) =
                super::checked_number("PIKKO_MONTHLY_CAP_USD", raw, cap, 5.0, "a number");
            assert_eq!(got, want, "{raw:?}");
            let refused = matches!(raw, Some(t) if !t.is_empty() && cap(t).is_none());
            assert_eq!(note.is_some(), refused, "{raw:?}");
        }
        let price = pikko_agent::prefs::parse_fallback_price;
        let (got, note) = super::checked_number("P", Some("-1"), price, 0.5, "x");
        assert_eq!(got, 0.5);
        assert!(note.unwrap().starts_with("P must be x"));
    }
}
