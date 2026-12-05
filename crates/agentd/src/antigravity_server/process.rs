use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::json;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::{ChildStdin, Command},
    sync::{Mutex, broadcast, mpsc},
};

use super::{connect::Client, install};
use crate::process_tree::ProcessTree;

struct Running {
    tree: ProcessTree,
    stdin: ChildStdin,
    client: Client,
    binary: PathBuf,
    version: Option<String>,
    /// When it last answered a heartbeat.
    answered: Instant,
}

/// A busy machine can delay one answer. Replacing the server ends every
/// conversation's running turn, so only one that stays silent is replaced.
const HEARTBEAT_ATTEMPTS: u32 = 3;

/// How long a server that is still running may go unanswering before it is
/// taken for hung and replaced. A machine short of memory stalls it for more
/// than one round of heartbeats: replaced then, it took two of the person's
/// turns with it, 46 and 58 minutes in, both while builds filled the memory.
const STALL_GRACE: Duration = Duration::from_secs(180);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(3);

/// What a caller is told while the server runs but does not answer.
pub(crate) const STALLED: &str =
    "Antigravity's server is not answering right now; it was left running so its turns can go on";

/// How patient the liveness check is; tests shorten it.
#[derive(Clone, Copy)]
struct Patience {
    heartbeat: Duration,
    grace: Duration,
}

enum Liveness {
    Answering,
    /// Running, but silent for less than the grace.
    Stalled,
    Gone,
}

/// The server's data folder under `~/.gemini`, Synchord's alone: other
/// Antigravity apps keep theirs beside it.
pub(super) const APP_DATA_DIR: &str = "antigravity-synchord";

pub(crate) struct Runtime {
    home: PathBuf,
    binary: Option<PathBuf>,
    patience: Patience,
    state: Mutex<Option<Running>>,
    generation: std::sync::atomic::AtomicU64,
    closing: AtomicBool,
    sandbox_available: AtomicU8,
    pub(crate) login_active: AtomicBool,
    pub(crate) urls: broadcast::Sender<String>,
}

impl Runtime {
    pub(crate) fn new(home: PathBuf, binary: Option<PathBuf>) -> Arc<Self> {
        Self::with_patience(
            home,
            binary,
            Patience {
                heartbeat: HEARTBEAT_TIMEOUT,
                grace: STALL_GRACE,
            },
        )
    }

    fn with_patience(home: PathBuf, binary: Option<PathBuf>, patience: Patience) -> Arc<Self> {
        let runtime = Arc::new(Self {
            home,
            binary,
            patience,
            state: Mutex::new(None),
            generation: std::sync::atomic::AtomicU64::new(0),
            closing: AtomicBool::new(false),
            sandbox_available: AtomicU8::new(0),
            login_active: AtomicBool::new(false),
            urls: broadcast::channel(8).0,
        });
        Self::monitor(&runtime);
        runtime
    }

    /// Where the server keeps what one conversation made for the person to
    /// see: its generated pictures and its documents (measured on 2.19.1,
    /// `brain/<conversation>/`).
    pub(crate) fn conversation_folder(&self, cascade: &str) -> PathBuf {
        self.home
            .join(".gemini")
            .join(APP_DATA_DIR)
            .join("brain")
            .join(cascade)
    }

    /// The Agent home directory used by this runtime.
    pub(crate) fn home_folder(&self) -> PathBuf {
        self.home.clone()
    }

    /// The configuration folder every Antigravity program shares: global
    /// skills, plugins, hooks, `mcp_config.json` and `config.json`.
    pub(crate) fn config_folder(&self) -> PathBuf {
        self.home.join(".gemini").join("config")
    }

    /// Built-in skills and plugins unpacked beside this runtime's data store.
    pub(crate) fn builtin_folder(&self) -> PathBuf {
        self.home.join(".gemini").join(APP_DATA_DIR).join("builtin")
    }

    pub(crate) async fn client(self: &Arc<Self>) -> Result<Client, String> {
        if self.closing.load(Ordering::Acquire) {
            return Err("Antigravity server is shutting down".into());
        }
        if !self.home.is_absolute() {
            return Err("Antigravity needs an absolute Agent home directory".into());
        }
        let mut state = self.state.lock().await;
        if self.closing.load(Ordering::Acquire) {
            return Err("Antigravity server is shutting down".into());
        }
        if let Some(running) = state.as_mut() {
            match liveness(running, self.patience).await? {
                Liveness::Answering => return Ok(running.client.clone()),
                // Its conversations' turns run on in it: not replaced for
                // being slow, only for staying silent past the grace.
                Liveness::Stalled => return Err(STALLED.into()),
                Liveness::Gone => {}
            }
        }
        // A failed connection is never replayed as a write. The next caller
        // gets a new generation and must reload its recorded native identity.
        if let Some(mut old) = state.take() {
            old.tree.start_kill();
            let _ = old.tree.wait().await;
        }
        // Starting it never installs or replaces a responsive server.
        let (path, version) = match &self.binary {
            Some(path) => {
                let path = crate::agent_registry::resolve_executable(path.as_os_str())
                    .ok_or("The configured Antigravity server is unavailable")?;
                let version = install::known_version(path.clone()).await.ok().flatten();
                (path, version)
            }
            None => {
                let (path, version) = install::installed_at(&self.home).await?;
                (path, Some(version))
            }
        };
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let running = self.spawn(path, version, generation).await?;
        let client = running.client.clone();
        *state = Some(running);
        Ok(client)
    }

    fn monitor(runtime: &Arc<Self>) {
        let weak = Arc::downgrade(runtime);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                let Some(runtime) = weak.upgrade() else {
                    break;
                };
                if runtime.closing.load(Ordering::Acquire) {
                    break;
                }
                if runtime.generation.load(Ordering::Acquire) > 0
                    && let Err(error) = runtime.client().await
                {
                    eprintln!("Antigravity server health: {error}");
                }
            }
        });
    }

    /// Report the actual running binary, even after maintenance has installed
    /// the next version alongside it. Custom unrecognized binaries have no
    /// invented version. The checksum is read once when the process starts.
    pub(crate) async fn running_info(&self) -> Option<(PathBuf, Option<String>)> {
        self.state
            .lock()
            .await
            .as_ref()
            .map(|running| (running.binary.clone(), running.version.clone()))
    }

    /// Running version or the directory version segment (`~/.antigravity-server/bin/<ver>/...`)
    /// when a binary is loaded directly without the managed checksum pin.
    pub(crate) async fn effective_version(&self) -> Option<String> {
        let (binary, version) = self.running_info().await?;
        version.or_else(|| install::directory_version(&binary))
    }

    async fn spawn(
        &self,
        binary: PathBuf,
        version: Option<String>,
        generation: u64,
    ) -> Result<Running, String> {
        let csrf = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let ide_version = override_ide_version(version.as_deref(), &binary);
        let mut command = Command::new(&binary);
        command
            .args([
                "--standalone",
                "--override_ide_name",
                "antigravity",
                "--subclient_type",
                "hub",
                "--override_ide_version",
                &ide_version,
                "--override_user_agent_name",
                "antigravity",
                "--http_server_port",
                "0",
                "--csrf_token",
                &csrf,
                "--app_data_dir",
                APP_DATA_DIR,
                "--api_server_url",
                "https://generativelanguage.googleapis.com",
                "--cloud_code_endpoint",
                "https://daily-cloudcode-pa.googleapis.com",
                "--disable_telemetry",
                "--exit_on_stdin_close",
            ])
            .envs(home_env(cfg!(windows), &self.home))
            .env("ANTIGRAVITY_VSCODE_HOST", "1")
            .current_dir(&self.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Its browser subagent finds the desktop's browser for Agents through
        // a folder of Synchord's own, not the person's `~/.config` or `%LOCALAPPDATA%`.
        // Clear inherited Desktop/browser overrides first so a coexisting Desktop
        // process or shell environment cannot hijack Synchord's server.
        for name in super::browser::CLEARED_ENV {
            command.env_remove(name);
        }
        if let Some(folder) = super::browser::config_home(&self.home) {
            command.envs(super::browser::env_vars(
                cfg!(windows),
                &folder,
                std::env::var_os("PATH").as_deref(),
                std::env::var_os("CHROME_DEVTOOLS_MCP_JS").as_deref(),
            ));
        }
        let mut tree =
            ProcessTree::spawn(&mut command).map_err(|_| "Cannot start Antigravity server")?;
        let stdin = tree
            .stdin()
            .ok_or("Antigravity server input is unavailable")?;
        let (ports, mut port) = mpsc::channel(4);
        if let Some(stdout) = tree.stdout() {
            tokio::spawn(read_output(stdout, ports.clone(), self.urls.clone()));
        }
        if let Some(stderr) = tree.stderr() {
            tokio::spawn(read_output(stderr, ports, self.urls.clone()));
        }
        let port = tokio::time::timeout(Duration::from_secs(30), port.recv())
            .await
            .map_err(|_| "Antigravity server startup timed out")?
            .ok_or("Antigravity server exited before publishing its port")?;
        let client = Client::new(port, csrf, generation)?;
        // Publishing the port precedes handler readiness on the real binary.
        let heartbeat = self.patience.heartbeat;
        let readiness = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if healthy(&client, heartbeat).await {
                    return Ok(());
                }
                if tree
                    .try_wait()
                    .map_err(|_| "Cannot inspect Antigravity startup")?
                    .is_some()
                {
                    return Err("Antigravity server exited during startup");
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        })
        .await
        .map_err(|_| "Antigravity server did not pass its startup heartbeat")?;
        readiness?;
        let sandbox = client
            .call_with_timeout("GetServerConfiguration", &json!({}), Duration::from_secs(2))
            .await
            .ok()
            .and_then(|value| {
                value
                    .pointer("/config/sandboxAvailable")
                    .and_then(serde_json::Value::as_bool)
            });
        self.set_sandbox_available(sandbox);
        Ok(Running {
            tree,
            stdin,
            client,
            binary,
            version,
            answered: Instant::now(),
        })
    }

    pub(crate) async fn stop_for_maintenance(&self) {
        if let Some(mut running) = self.state.lock().await.take() {
            drop(running.stdin);
            if tokio::time::timeout(Duration::from_secs(3), running.tree.wait())
                .await
                .is_err()
            {
                running.tree.start_kill();
                let _ = running.tree.wait().await;
            }
        }
    }

    /// Submit one user-confirmed `RecordAnalyticsEvent` through a dedicated
    /// one-shot server started without `--disable_telemetry` and with an
    /// isolated `--app_data_dir` (`antigravity-synchord-feedback`).
    ///
    /// Synchord's long-running server stays on `--disable_telemetry` so normal
    /// turns emit no ambient telemetry; in 2.34.0 `--disable_telemetry` wires
    /// `DummyTelemetryClient` inside `setUpClients`, which would silently drop
    /// `RecordAnalyticsEvent` if called on that process. Closing stdin triggers
    /// `--exit_on_stdin_close` -> `Server.Shutdown` -> `AntigravityClient.Shutdown`
    /// so Clearcut flushes before exit.
    pub(crate) async fn send_feedback_event(
        &self,
        payload: &serde_json::Value,
    ) -> Result<(), String> {
        const FEEDBACK_APP_DATA_DIR: &str = "antigravity-synchord-feedback";
        if self.closing.load(Ordering::Acquire) {
            return Err("Antigravity server is shutting down".into());
        }
        if !self.home.is_absolute() {
            return Err("Antigravity needs an absolute Agent home directory".into());
        }
        let (binary, version) = match self.running_info().await {
            Some(info) => info,
            None => match &self.binary {
                Some(path) => {
                    let path = crate::agent_registry::resolve_executable(path.as_os_str())
                        .ok_or("The configured Antigravity server is unavailable")?;
                    let version = install::known_version(path.clone()).await.ok().flatten();
                    (path, version)
                }
                None => {
                    let (path, version) = install::installed_at(&self.home).await?;
                    (path, Some(version))
                }
            },
        };
        let csrf = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let ide_version = override_ide_version(version.as_deref(), &binary);
        let mut command = Command::new(&binary);
        command
            .args([
                "--standalone",
                "--override_ide_name",
                "antigravity",
                "--subclient_type",
                "hub",
                "--override_ide_version",
                &ide_version,
                "--override_user_agent_name",
                "antigravity",
                "--http_server_port",
                "0",
                "--csrf_token",
                &csrf,
                "--app_data_dir",
                FEEDBACK_APP_DATA_DIR,
                "--api_server_url",
                "https://generativelanguage.googleapis.com",
                "--cloud_code_endpoint",
                "https://daily-cloudcode-pa.googleapis.com",
                "--exit_on_stdin_close",
            ])
            .envs(home_env(cfg!(windows), &self.home))
            .env("ANTIGRAVITY_VSCODE_HOST", "1")
            .current_dir(&self.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in super::browser::CLEARED_ENV {
            command.env_remove(name);
        }
        let mut tree = ProcessTree::spawn(&mut command)
            .map_err(|_| "Cannot start Antigravity feedback helper")?;
        let stdin = tree
            .stdin()
            .ok_or("Antigravity feedback helper input is unavailable")?;
        let (ports, mut port_rx) = mpsc::channel(4);
        let urls = broadcast::channel(4).0;
        if let Some(stdout) = tree.stdout() {
            tokio::spawn(read_output(stdout, ports.clone(), urls.clone()));
        }
        if let Some(stderr) = tree.stderr() {
            tokio::spawn(read_output(stderr, ports, urls));
        }
        let startup = async {
            let port = tokio::time::timeout(Duration::from_secs(30), port_rx.recv())
                .await
                .map_err(|_| "Antigravity feedback helper startup timed out".to_owned())?
                .ok_or_else(|| {
                    "Antigravity feedback helper exited before publishing its port".to_owned()
                })?;
            let client = Client::new(port, csrf, 0)?;
            let heartbeat = self.patience.heartbeat;
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    if healthy(&client, heartbeat).await {
                        return Ok(());
                    }
                    if tree
                        .try_wait()
                        .map_err(|_| "Cannot inspect Antigravity feedback helper".to_owned())?
                        .is_some()
                    {
                        return Err("Antigravity feedback helper exited during startup".to_owned());
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            })
            .await
            .map_err(|_| {
                "Antigravity feedback helper did not pass its startup heartbeat".to_owned()
            })??;
            client
                .call_with_timeout("RecordAnalyticsEvent", payload, Duration::from_secs(15))
                .await?;
            Ok::<(), String>(())
        }
        .await;
        drop(stdin);
        if tokio::time::timeout(Duration::from_secs(10), tree.wait())
            .await
            .is_err()
        {
            tree.start_kill();
            let _ = tree.wait().await;
        }
        let feedback_dir = self.home.join(".gemini").join(FEEDBACK_APP_DATA_DIR);
        let _ = tokio::fs::remove_dir_all(&feedback_dir).await;
        startup
    }

    fn set_sandbox_available(&self, available: Option<bool>) {
        let state = match available {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        self.sandbox_available.store(state, Ordering::Release);
    }

    pub(super) fn sandbox_available(&self) -> Option<bool> {
        match self.sandbox_available.load(Ordering::Acquire) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    pub(crate) async fn shutdown(&self) {
        self.closing.store(true, Ordering::Release);
        self.stop_for_maintenance().await;
    }
}

/// Whether the running server still serves. An exited process does not; a
/// live one is asked, and asked again; one that does not answer is given up
/// on only once it has been silent for the grace.
async fn liveness(running: &mut Running, patience: Patience) -> Result<Liveness, String> {
    let exited = |running: &mut Running| {
        running
            .tree
            .try_wait()
            .map(|status| status.is_some())
            .map_err(|_| "Cannot inspect Antigravity server".to_owned())
    };
    if exited(running)? {
        return Ok(Liveness::Gone);
    }
    for attempt in 0..HEARTBEAT_ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if exited(running)? {
                return Ok(Liveness::Gone);
            }
        }
        if healthy(&running.client, patience.heartbeat).await {
            running.answered = Instant::now();
            return Ok(Liveness::Answering);
        }
    }
    Ok(if running.answered.elapsed() < patience.grace {
        Liveness::Stalled
    } else {
        Liveness::Gone
    })
}

async fn healthy(client: &Client, timeout: Duration) -> bool {
    client
        .call_with_timeout("Heartbeat", &json!({}), timeout)
        .await
        .is_ok()
}

async fn read_output<R: AsyncRead + Unpin>(
    reader: R,
    ports: mpsc::Sender<u16>,
    urls: broadcast::Sender<String>,
) {
    let mut reader = BufReader::new(reader);
    let mut bytes = Vec::new();
    let mut oversized = false;
    loop {
        // Bound a line without retaining arbitrary server output or secrets.
        let read = match reader.fill_buf().await {
            Ok(b) if !b.is_empty() => b,
            _ => break,
        };
        let end = read.iter().position(|b| *b == b'\n');
        let take = end.unwrap_or(read.len());
        if !oversized && bytes.len() + take <= 64 * 1024 {
            bytes.extend_from_slice(&read[..take]);
        } else {
            // Drain this line and keep consuming the pipe. Closing a reader
            // here could block startup or discard a later Login URL.
            oversized = true;
            bytes.clear();
        }
        reader.consume(take + usize::from(end.is_some()));
        if end.is_none() {
            continue;
        }
        if !oversized && let Ok(line) = std::str::from_utf8(&bytes) {
            if let Some(port) = port_from_line(line) {
                let _ = ports.try_send(port);
            }
            if let Some(url) = login_url(line) {
                let _ = urls.send(url.to_owned());
            }
        }
        bytes.clear();
        oversized = false;
    }
}

pub(super) fn port_from_line(line: &str) -> Option<u16> {
    let (_, rest) = line.split_once("port at ")?;
    let (number, kind) = rest.split_once(" for ")?;
    if kind.trim() != "HTTP" {
        return None;
    }
    number.parse().ok().filter(|port| *port != 0)
}

fn home_env(windows: bool, home: &std::path::Path) -> Vec<(&'static str, &std::path::Path)> {
    let mut vars = vec![("HOME", home)];
    if windows {
        vars.push(("USERPROFILE", home));
    }
    vars
}

fn login_url(line: &str) -> Option<&str> {
    let (_, url) = line.split_once("ANTIGRAVITY_OPEN_URL: ")?;
    let url = url.trim();
    let parsed = reqwest::Url::parse(url).ok()?;
    (parsed.scheme() == "https"
        && parsed.host_str() == Some("accounts.google.com")
        && parsed.username().is_empty()
        && parsed.password().is_none())
    .then_some(url)
}

static SHARED: OnceLock<Arc<Runtime>> = OnceLock::new();
pub(crate) fn shared() -> &'static Arc<Runtime> {
    SHARED.get_or_init(|| {
        Runtime::new(
            install::home().unwrap_or_default(),
            std::env::var_os("SYNCHORD_ANTIGRAVITY_SERVER_PATH").map(PathBuf::from),
        )
    })
}

pub(super) fn known_sandbox_available() -> Option<bool> {
    SHARED.get().and_then(|runtime| runtime.sandbox_available())
}

pub(crate) async fn stop_for_maintenance() {
    if let Some(runtime) = SHARED.get() {
        runtime.stop_for_maintenance().await;
    }
}

pub(crate) async fn shutdown() {
    if let Some(runtime) = SHARED.get() {
        runtime.shutdown().await;
    }
}

/// Choose the `--override_ide_version` flag passed to `language_server`.
/// Verified installations supply their reviewed version; an explicit custom
/// override inside a `<semver>/` folder keeps `running.version = None` for
/// display while still passing its directory semver here so server-side Mendel
/// flags (such as conversation-scoped permissions on 2.31+) stay enabled.
fn override_ide_version(known: Option<&str>, binary: &Path) -> String {
    known
        .map(str::to_owned)
        .or_else(|| install::directory_version(binary))
        .unwrap_or_else(|| install::VERSION.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn oversized_output_is_drained_without_losing_the_port_or_login_url() {
        let mut output = vec![b'x'; 70 * 1024];
        output.extend_from_slice(b" port at 1111 for HTTP\n");
        output.extend_from_slice(b"listening on random port at 4321 for HTTP\nANTIGRAVITY_OPEN_URL: https://accounts.google.com/o/oauth2/auth?fixture=true\n");
        let (ports, mut found) = mpsc::channel(2);
        let (urls, mut links) = broadcast::channel(2);
        read_output(&output[..], ports, urls).await;
        assert_eq!(found.recv().await, Some(4321));
        assert_eq!(found.recv().await, None);
        assert!(
            links
                .recv()
                .await
                .unwrap()
                .starts_with("https://accounts.google.com/")
        );
    }
    #[test]
    fn output_accepts_only_http_ports_and_official_login_urls() {
        assert_eq!(
            port_from_line("log: listening on random port at 3142 for HTTP"),
            Some(3142)
        );
        assert_eq!(
            port_from_line("listening on random port at 3142 for HTTPS"),
            None
        );
        assert_eq!(port_from_line("port at 0 for HTTP"), None);
        assert!(
            login_url("ANTIGRAVITY_OPEN_URL: https://accounts.google.com/o/oauth2/auth?x=1")
                .is_some()
        );
        assert!(
            login_url("ANTIGRAVITY_OPEN_URL: https://accounts.google.com.evil.test/auth").is_none()
        );
        let win = std::path::Path::new(r"C:\Users\me");
        assert_eq!(home_env(true, win), [("HOME", win), ("USERPROFILE", win)]);
        let unix = std::path::Path::new("/home/me");
        assert_eq!(home_env(false, unix), [("HOME", unix)]);

        let mut command = Command::new("echo");
        for name in super::super::browser::CLEARED_ENV {
            command.env_remove(name);
        }
        let folder = std::path::Path::new("/tmp/synchord-browser");
        command.envs(super::super::browser::env_vars(
            true,
            folder,
            Some(std::ffi::OsStr::new(r"C:\Windows")),
            Some(std::ffi::OsStr::new(r"C:\Desktop\chrome-devtools-mcp.js")),
        ));
        let envs: std::collections::HashMap<_, _> = command
            .as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|s| s.to_os_string()),
                )
            })
            .collect();
        assert_eq!(envs.get("AGY_BROWSER_WS_URL"), Some(&None));
        assert_eq!(envs.get("CHROME_DEVTOOLS_MCP_COMMAND"), Some(&None));
        assert_eq!(
            envs.get("CHROME_DEVTOOLS_MCP_JS").and_then(|v| v.as_ref()),
            Some(&folder.join("chrome-devtools-mcp-shim.cjs").into_os_string())
        );
        assert_eq!(
            envs.get("SYNCHORD_CHROME_DEVTOOLS_MCP_JS")
                .and_then(|v| v.as_ref()),
            Some(&std::ffi::OsString::from(
                r"C:\Desktop\chrome-devtools-mcp.js"
            ))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn one_lazy_process_serves_many_callers_and_restarts_after_a_crash() {
        let home = tempfile::tempdir().unwrap();
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py");
        let runtime = Runtime::new(home.path().to_owned(), Some(fixture));
        assert!(!home.path().join("fixture-starts").exists());
        let (first, second) = tokio::join!(runtime.client(), runtime.client());
        let first = first.unwrap();
        assert_eq!(first.generation, second.unwrap().generation);
        let starts = || {
            std::fs::read_to_string(home.path().join("fixture-starts"))
                .unwrap()
                .lines()
                .count()
        };
        assert_eq!(starts(), 1);
        assert_eq!(
            first.call("GetAuthStatus", &json!({})).await.unwrap()["authResult"]["hasValidAuth"],
            false
        );
        let mut stream = first
            .stream("FixtureStream", &json!({"subscriberId":"owned"}))
            .await
            .unwrap();
        assert_eq!(stream.next().await.unwrap(), Some(json!({"step":1})));
        assert_eq!(stream.next().await.unwrap(), Some(json!({"step":2})));
        assert!(stream.next().await.unwrap().is_none());
        let mut stream = first
            .stream("FixtureStreamError", &json!({}))
            .await
            .unwrap();
        let error = stream.next().await.unwrap_err();
        assert!(error.contains("permission_denied"));
        assert!(!error.contains("private"));
        runtime
            .state
            .lock()
            .await
            .as_mut()
            .unwrap()
            .tree
            .start_kill();
        let restarted = runtime.client().await.unwrap();
        assert!(restarted.generation > first.generation);
        assert_eq!(starts(), 2);
        runtime.shutdown().await;
        assert!(runtime.client().await.is_err());
    }

    // Replaced for three unanswered heartbeats while builds
    // filled the machine's memory, the server took two of the person's
    // turns with it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_running_server_that_is_slow_to_answer_is_left_running_until_the_grace_runs_out() {
        let home = tempfile::tempdir().unwrap();
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/antigravity-server.py");
        let patience = Patience {
            heartbeat: Duration::from_millis(500),
            grace: Duration::from_secs(5),
        };
        let runtime = Runtime::with_patience(home.path().to_owned(), Some(fixture), patience);
        let first = runtime.client().await.unwrap();
        let starts = || {
            std::fs::read_to_string(home.path().join("fixture-starts"))
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let stall = home.path().join("fixture-stall");
        // Its heartbeats go unanswered: it is told to be busy, not replaced.
        std::fs::write(&stall, &starts()[0]).unwrap();
        assert_eq!(runtime.client().await.err().as_deref(), Some(STALLED));
        assert_eq!(starts().len(), 1);
        // It answers again: the same server, its conversations' turns untouched.
        std::fs::remove_file(&stall).unwrap();
        assert_eq!(runtime.client().await.unwrap().generation, first.generation);
        // Silent past the grace, it is taken for hung and replaced.
        std::fs::write(&stall, &starts()[0]).unwrap();
        tokio::time::sleep(patience.grace).await;
        let replaced = runtime.client().await.unwrap();
        assert!(replaced.generation > first.generation);
        assert_eq!(starts().len(), 2);
        runtime.shutdown().await;
    }

    #[tokio::test]
    async fn a_missing_component_is_reported_and_never_fetched() {
        // No executable is named and none is installed in this home. The
        // answer is immediate and local: nothing here may reach the network.
        let home = tempfile::tempdir().unwrap();
        assert!(!install::entry_at(home.path()).exists());
        let error =
            tokio::time::timeout(Duration::from_secs(5), install::installed_at(home.path()))
                .await
                .expect("a missing component is not waited for")
                .unwrap_err();
        assert_eq!(error, install::MISSING);
        assert!(
            !home.path().join(".antigravity-server").exists(),
            "nothing was staged or downloaded"
        );
    }

    #[test]
    fn override_ide_version_uses_known_then_semver_parent_then_pin() {
        assert_eq!(
            override_ide_version(
                Some("2.33.0"),
                Path::new("/home/u/.antigravity-server/bin/2.34.0/language_server")
            ),
            "2.33.0"
        );
        assert_eq!(
            override_ide_version(
                None,
                Path::new("/home/u/.antigravity-server/bin/2.34.0/language_server")
            ),
            "2.34.0"
        );
        assert_eq!(
            override_ide_version(None, Path::new("/opt/antigravity/bin/language_server")),
            install::VERSION
        );
    }
}
