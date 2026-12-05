//! A browser for Antigravity's own browser subagent.
//!
//! The subagent drives Chrome through `chrome-devtools-mcp --autoConnect`,
//! which the server starts and which reads `DevToolsActivePort` under
//! `$CHROME_CONFIG_HOME/google-chrome` before `$XDG_CONFIG_HOME` and
//! `~/.config` (measured on 2.19.1 with chrome-devtools-mcp 1.10.1; neither `AGY_BROWSER_WS_URL` nor `--cdp_port` was used). The
//! server is given a folder of Synchord's own as that home, whose port file
//! names this relay, so the person's own `~/.config/google-chrome` is never
//! read or written.
//!
//! Nothing is started until the subagent connects: then the desktop is asked
//! for its browser for Agents (`agentBrowser.ensure`: headless unless the
//! person chose to see its window, in a profile of its own) and the
//! connection is passed through to it. The subagent's DevTools client stays
//! connected after its task, so idleness is measured on the traffic: once
//! nothing has passed for a while the connections are cut and the desktop is
//! told it may close that browser (`agentBrowser.release`). The client
//! connects again when it is next used, and the browser starts again.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::json;
use synchord_protocol::{AgentBrowserEndpoint, RpcClient};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

/// A request head larger than this is not a DevTools client's.
const HEAD_LIMIT: usize = 16 * 1024;
/// How long a browser stays once nothing passes to or from it.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// Starting a browser and reading its port, on a busy machine.
const ENSURE_TIMEOUT: Duration = Duration::from_secs(45);

static DESKTOP: OnceLock<RpcClient> = OnceLock::new();
static OFFERED: AtomicBool = AtomicBool::new(false);
static SHARED: OnceLock<Option<Arc<Relay>>> = OnceLock::new();

/// The service's one desktop, which starts the browser.
pub(crate) fn attach(desktop: RpcClient) {
    let _ = DESKTOP.set(desktop);
}

/// Whether that desktop said it can start a browser for an Agent.
pub(crate) fn offer(on: bool) {
    OFFERED.store(on, Ordering::Relaxed);
}

fn desktop() -> Option<RpcClient> {
    OFFERED
        .load(Ordering::Relaxed)
        .then(|| DESKTOP.get().cloned())
        .flatten()
}

/// The folder the server is to take as `CHROME_CONFIG_HOME`, with the port
/// file that names the relay written into it; `None` when the relay cannot
/// listen, and the server is left to its own lookup.
pub(crate) fn config_home(home: &Path) -> Option<PathBuf> {
    let relay = SHARED
        .get_or_init(|| match Relay::start(Arc::new(desktop), idle()) {
            Ok(relay) => Some(relay),
            Err(error) => {
                eprintln!("Antigravity browser relay: {error}");
                None
            }
        })
        .as_ref()?;
    let folder = folder(home);
    match write_port_file(&folder, relay.port, &relay.path()) {
        Ok(()) => Some(folder),
        Err(error) => {
            eprintln!("Antigravity browser relay: {error}");
            None
        }
    }
}

/// The idle time; `SYNCHORD_ANTIGRAVITY_BROWSER_IDLE_SECS` shortens it for an
/// acceptance run that watches a browser go and come back.
fn idle() -> Duration {
    std::env::var("SYNCHORD_ANTIGRAVITY_BROWSER_IDLE_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map_or(IDLE, Duration::from_secs)
}

/// Inside the server's own data folder (`~/.gemini/antigravity-synchord`).
fn folder(home: &Path) -> PathBuf {
    home.join(".gemini")
        .join(super::process::APP_DATA_DIR)
        .join("browser")
}

const WINDOWS_MCP_SHIM: &str = r#"const { spawn } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const env = Object.assign({}, process.env);
if (env.LOCALAPPDATA && !env.NPM_CONFIG_CACHE && !env.npm_config_cache) {
  env.NPM_CONFIG_CACHE = path.join(env.LOCALAPPDATA, "npm-cache");
}
env.LOCALAPPDATA = __dirname;
env.CHROME_CONFIG_HOME = __dirname;
delete env.AGY_BROWSER_WS_URL;
const customJs = env.SYNCHORD_CHROME_DEVTOOLS_MCP_JS;
delete env.SYNCHORD_CHROME_DEVTOOLS_MCP_JS;
const args = ["-y", "chrome-devtools-mcp@latest", ...process.argv.slice(2)];
const npxCli = path.join(path.dirname(process.execPath), "node_modules", "npm", "bin", "npx-cli.js");
const useNode = process.platform === "win32" && fs.existsSync(npxCli);
const child = spawn(
  customJs || useNode ? process.execPath : process.platform === "win32" ? "npx.cmd" : "npx",
  customJs ? [customJs, ...process.argv.slice(2)] : useNode ? [npxCli, ...args] : args,
  { stdio: "inherit", env, shell: !customJs && process.platform === "win32" && !useNode, windowsHide: true }
);
child.on("exit", (code) => process.exit(code ?? 1));
child.on("error", () => process.exit(1));
"#;

fn write_atomic(target: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::atomic_file::write(target, content)
}

/// Written as Chrome writes it: the port, a newline, the browser's path.
/// Both Linux (`google-chrome/DevToolsActivePort` under `CHROME_CONFIG_HOME`)
/// and Windows (`Google/Chrome/User Data/DevToolsActivePort` under the shim's
/// scoped `LOCALAPPDATA`) are populated alongside `agy-node.cmd` and
/// `chrome-devtools-mcp-shim.cjs`.
fn write_port_file(folder: &Path, port: u16, path: &str) -> std::io::Result<()> {
    let payload = format!("{port}\n{path}");
    write_atomic(
        &folder.join("google-chrome").join("DevToolsActivePort"),
        payload.as_bytes(),
    )?;
    write_atomic(
        &folder
            .join("Google")
            .join("Chrome")
            .join("User Data")
            .join("DevToolsActivePort"),
        payload.as_bytes(),
    )?;
    write_atomic(&folder.join("agy-node.cmd"), b"@node.exe %*\r\n")?;
    write_atomic(
        &folder.join("chrome-devtools-mcp-shim.cjs"),
        WINDOWS_MCP_SHIM.as_bytes(),
    )
}

/// Browser discovery and MCP overrides cleared before spawning the server so an
/// inherited Desktop or user-shell browser environment cannot hijack Synchord.
pub(crate) const CLEARED_ENV: &[&str] = &[
    "CHROME_CONFIG_HOME",
    "AGY_BROWSER_ACTIVE_PORT_FILE",
    "AGY_BROWSER_WS_URL",
    "CHROME_DEVTOOLS_MCP_JS",
    "CHROME_DEVTOOLS_MCP_COMMAND",
    "CHROME_DEVTOOLS_MCP_DIR",
    "CHROME_DEVTOOLS_MCP_NODE_DIR",
    "SYNCHORD_CHROME_DEVTOOLS_MCP_JS",
];

/// Environment variables that wire the server's browser subagent and
/// `mcp.DiscoverElectronCDP()` to `folder` without altering the server's own
/// `LOCALAPPDATA`.
pub(crate) fn env_vars(
    windows: bool,
    folder: &Path,
    existing_path: Option<&std::ffi::OsStr>,
    existing_mcp_js: Option<&std::ffi::OsStr>,
) -> Vec<(&'static str, std::ffi::OsString)> {
    let mut vars = vec![
        ("CHROME_CONFIG_HOME", folder.as_os_str().to_owned()),
        (
            "AGY_BROWSER_ACTIVE_PORT_FILE",
            folder
                .join("google-chrome")
                .join("DevToolsActivePort")
                .into_os_string(),
        ),
    ];
    if windows {
        vars.push((
            "CHROME_DEVTOOLS_MCP_JS",
            folder.join("chrome-devtools-mcp-shim.cjs").into_os_string(),
        ));
        if let Some(custom) = existing_mcp_js.filter(|value| !value.is_empty()) {
            vars.push(("SYNCHORD_CHROME_DEVTOOLS_MCP_JS", custom.to_owned()));
        }
        let mut path = folder.as_os_str().to_owned();
        if let Some(existing) = existing_path.filter(|value| !value.is_empty()) {
            path.push(";");
            path.push(existing);
        }
        vars.push(("PATH", path));
    }
    vars
}

type DesktopSource = Arc<dyn Fn() -> Option<RpcClient> + Send + Sync>;

struct Relay {
    port: u16,
    token: String,
    desktop: DesktopSource,
    idle: Duration,
    started: Instant,
    /// When anything last passed, in milliseconds since `started`.
    last: AtomicU64,
    /// A connection reached the browser since the desktop was last told to
    /// release it.
    holding: AtomicBool,
    /// Changed to cut every connection.
    cut: tokio::sync::watch::Sender<u64>,
}

impl Relay {
    fn start(desktop: DesktopSource, idle: Duration) -> std::io::Result<Arc<Self>> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let listener = TcpListener::from_std(listener)?;
        let relay = Arc::new(Self {
            port: listener.local_addr()?.port(),
            token: format!("synchord-{}", uuid::Uuid::new_v4().simple()),
            desktop,
            idle,
            started: Instant::now(),
            last: AtomicU64::new(0),
            holding: AtomicBool::new(false),
            cut: tokio::sync::watch::channel(0).0,
        });
        tokio::spawn(watch_idle(Arc::downgrade(&relay)));
        let serving = relay.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        tokio::spawn(serving.clone().serve(stream));
                    }
                    Err(error) => {
                        eprintln!("Antigravity browser relay accept: {error}");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        });
        Ok(relay)
    }

    fn path(&self) -> String {
        format!("/devtools/browser/{}", self.token)
    }

    async fn serve(self: Arc<Self>, mut client: TcpStream) {
        let Ok(Some((head, rest))) = timeout(Duration::from_secs(10), read_head(&mut client)).await
        else {
            return;
        };
        // Only the browser's own connection, by the path the port file
        // names: other local programs get nothing from it.
        if request_target(&head).as_deref() != Some(self.path().as_str()) {
            return refuse(&mut client, "404 Not Found", "Not a Synchord browser path.").await;
        }
        let endpoint = match self.ensure().await {
            Ok(endpoint) => endpoint,
            Err(message) => return refuse(&mut client, "503 Service Unavailable", &message).await,
        };
        let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", endpoint.port)).await else {
            return refuse(
                &mut client,
                "502 Bad Gateway",
                "The desktop's browser for Agents could not be reached from the service; on Windows, WSL needs its mirrored networking for it.",
            )
            .await;
        };
        let Some(head) = rewrite(&head, &endpoint) else {
            return;
        };
        self.touch();
        self.holding.store(true, Ordering::Release);
        if upstream.write_all(&head).await.is_err() || upstream.write_all(&rest).await.is_err() {
            return;
        }
        self.pump(client, upstream).await;
    }

    /// Both ways until either side ends or the connections are cut, noting
    /// that something passed.
    async fn pump(&self, client: TcpStream, upstream: TcpStream) {
        let mut cut = self.cut.subscribe();
        let (mut client_read, mut client_write) = client.into_split();
        let (mut upstream_read, mut upstream_write) = upstream.into_split();
        let (mut out, mut back) = (vec![0u8; 16 * 1024], vec![0u8; 16 * 1024]);
        loop {
            tokio::select! {
                read = client_read.read(&mut out) => match read {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        self.touch();
                        if upstream_write.write_all(&out[..read]).await.is_err() {
                            break;
                        }
                    }
                },
                read = upstream_read.read(&mut back) => match read {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        self.touch();
                        if client_write.write_all(&back[..read]).await.is_err() {
                            break;
                        }
                    }
                },
                _ = cut.changed() => break,
            }
        }
    }

    fn touch(&self) {
        self.last
            .store(self.started.elapsed().as_millis() as u64, Ordering::Release);
    }

    async fn ensure(&self) -> Result<AgentBrowserEndpoint, String> {
        let desktop = (self.desktop)().ok_or(
            "Synchord's desktop is not connected, or it cannot start a browser for Antigravity.",
        )?;
        let answer = timeout(
            ENSURE_TIMEOUT,
            desktop.call("agentBrowser.ensure", json!({})),
        )
        .await
        .map_err(|_| "The desktop's browser for Agents did not start in time.".to_owned())?
        .map_err(|error| match error {
            synchord_protocol::RpcTransportError::Remote { message, .. } => message,
            other => other.to_string(),
        })?;
        let endpoint: AgentBrowserEndpoint =
            serde_json::from_value(answer).map_err(|error| error.to_string())?;
        valid(&endpoint)
            .then_some(endpoint)
            .ok_or_else(|| "The desktop named an invalid browser endpoint.".to_owned())
    }
}

/// Once nothing has passed for the idle time, the connections are cut and
/// the desktop is told it may close the browser: once, until a connection
/// reaches it again.
async fn watch_idle(relay: std::sync::Weak<Relay>) {
    let tick = relay
        .upgrade()
        .map(|relay| (relay.idle / 4).clamp(Duration::from_millis(10), Duration::from_secs(30)))
        .unwrap_or_default();
    loop {
        tokio::time::sleep(tick).await;
        let Some(relay) = relay.upgrade() else {
            return;
        };
        let quiet = relay.started.elapsed().as_millis() as u64
            - relay
                .last
                .load(Ordering::Acquire)
                .min(relay.started.elapsed().as_millis() as u64);
        if quiet < relay.idle.as_millis() as u64 || !relay.holding.swap(false, Ordering::AcqRel) {
            continue;
        }
        relay.cut.send_modify(|generation| *generation += 1);
        if let Some(desktop) = (relay.desktop)() {
            let _ = desktop.notify("agentBrowser.release", json!({})).await;
        }
    }
}

/// The request head, and whatever the client sent after it already.
async fn read_head(stream: &mut TcpStream) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut head = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        head.extend_from_slice(&chunk[..read]);
        if let Some(end) = head.windows(4).position(|window| window == b"\r\n\r\n") {
            let rest = head.split_off(end + 4);
            return Some((head, rest));
        }
        if head.len() > HEAD_LIMIT {
            return None;
        }
    }
}

/// A GET's target, as its request line names it.
fn request_target(head: &[u8]) -> Option<String> {
    let line = std::str::from_utf8(head).ok()?.split("\r\n").next()?;
    let mut parts = line.split(' ');
    (parts.next()? == "GET").then(|| parts.next().map(str::to_owned))?
}

/// The same request for the browser itself: its own path, and its address
/// as the host (Chrome refuses a host that is neither an address nor
/// localhost).
fn rewrite(head: &[u8], endpoint: &AgentBrowserEndpoint) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let mut request = lines.next()?.split(' ');
    let (method, _, version) = (request.next()?, request.next()?, request.next()?);
    let mut out = format!("{method} {} {version}\r\n", endpoint.path);
    for line in lines.filter(|line| !line.is_empty()) {
        if line
            .get(..5)
            .is_some_and(|name| name.eq_ignore_ascii_case("host:"))
        {
            out.push_str(&format!("Host: 127.0.0.1:{}\r\n", endpoint.port));
        } else {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("\r\n");
    Some(out.into_bytes())
}

fn valid(endpoint: &AgentBrowserEndpoint) -> bool {
    endpoint.port != 0
        && endpoint.path.len() <= 200
        && endpoint
            .path
            .strip_prefix("/devtools/browser/")
            .is_some_and(|id| {
                !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
}

async fn refuse(client: &mut TcpStream, status: &str, message: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{message}",
        message.len()
    );
    let _ = client.write_all(response.as_bytes()).await;
    let _ = client.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use synchord_protocol::{RpcInbound, RpcInbox, connect_rpc};
    use tokio::sync::Mutex;

    /// A stand-in for the Electron host: answers `agentBrowser.ensure` with
    /// `endpoint` and records what it was asked and told.
    struct Desktop {
        client: RpcClient,
        log: Arc<Mutex<Vec<String>>>,
        _inbox: RpcInbox,
    }

    fn desktop(endpoint: Option<AgentBrowserEndpoint>) -> Desktop {
        let (service_side, desktop_side) = tokio::io::duplex(1 << 16);
        let (service_read, service_write) = tokio::io::split(service_side);
        let (desktop_read, desktop_write) = tokio::io::split(desktop_side);
        let (client, inbox) = connect_rpc(service_read, service_write);
        let (answer, mut requests) = connect_rpc(desktop_read, desktop_write);
        let log = Arc::new(Mutex::new(Vec::new()));
        let recorded = log.clone();
        tokio::spawn(async move {
            while let Some(inbound) = requests.recv().await {
                match inbound {
                    RpcInbound::Request(request) => {
                        recorded.lock().await.push(request.method.clone());
                        match &endpoint {
                            Some(endpoint) => {
                                let _ = answer
                                    .respond_success(
                                        request.id,
                                        serde_json::to_value(endpoint).unwrap(),
                                    )
                                    .await;
                            }
                            None => {
                                let _ = answer
                                    .respond_error(request.id, -32000, "No browser was found.")
                                    .await;
                            }
                        }
                    }
                    RpcInbound::Notification(notification) => {
                        recorded.lock().await.push(notification.method);
                    }
                    RpcInbound::ProtocolError(_) => {}
                }
            }
        });
        Desktop {
            client,
            log,
            _inbox: inbox,
        }
    }

    /// A browser that answers an upgrade and echoes what follows, recording
    /// the head it was sent.
    async fn browser() -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads = Arc::new(Mutex::new(Vec::new()));
        let recorded = heads.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let Some((head, rest)) = read_head(&mut stream).await else {
                        return;
                    };
                    recorded.lock().await.push(String::from_utf8(head).unwrap());
                    stream
                        .write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r\n")
                        .await
                        .unwrap();
                    stream.write_all(&rest).await.unwrap();
                    let mut buffer = [0u8; 256];
                    while let Ok(read) = stream.read(&mut buffer).await {
                        if read == 0 || stream.write_all(&buffer[..read]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        (port, heads)
    }

    fn relay(desktop: Option<RpcClient>, idle: Duration) -> Arc<Relay> {
        Relay::start(Arc::new(move || desktop.clone()), idle).unwrap()
    }

    async fn exchange(relay: &Relay, target: &str, after_head: &[u8]) -> (TcpStream, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", relay.port)).await.unwrap();
        let request = format!(
            "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            relay.port
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        stream.write_all(after_head).await.unwrap();
        let mut answer = vec![0u8; 512];
        let read = timeout(Duration::from_secs(5), stream.read(&mut answer))
            .await
            .unwrap()
            .unwrap();
        answer.truncate(read);
        (stream, String::from_utf8_lossy(&answer).into_owned())
    }

    #[tokio::test]
    async fn a_connection_starts_the_desktop_browser_and_passes_through() {
        let (port, heads) = browser().await;
        let desktop = desktop(Some(AgentBrowserEndpoint {
            port,
            path: "/devtools/browser/real-1".into(),
        }));
        let relay = relay(Some(desktop.client.clone()), IDLE);
        let (mut stream, answer) = exchange(&relay, &relay.path(), b"early").await;
        assert!(answer.starts_with("HTTP/1.1 101"), "{answer}");
        // Whatever followed the head still reaches the browser.
        let mut answer = answer;
        while !answer.contains("early") {
            let mut more = [0u8; 64];
            let read = stream.read(&mut more).await.unwrap();
            answer.push_str(&String::from_utf8_lossy(&more[..read]));
        }
        stream.write_all(b"ping").await.unwrap();
        let mut echo = [0u8; 4];
        stream.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, b"ping");
        let head = heads.lock().await[0].clone();
        assert!(
            head.starts_with("GET /devtools/browser/real-1 HTTP/1.1\r\n"),
            "{head}"
        );
        assert!(
            head.contains(&format!("Host: 127.0.0.1:{port}\r\n")),
            "{head}"
        );
        assert!(head.contains("Upgrade: websocket\r\n"), "{head}");
        assert_eq!(*desktop.log.lock().await, vec!["agentBrowser.ensure"]);
    }

    #[tokio::test]
    async fn another_path_is_refused_without_starting_anything() {
        let desktop = desktop(Some(AgentBrowserEndpoint {
            port: 1,
            path: "/devtools/browser/real-1".into(),
        }));
        let relay = relay(Some(desktop.client.clone()), IDLE);
        for target in ["/json/version", "/devtools/browser/someone-else", "/"] {
            let (_, answer) = exchange(&relay, target, b"").await;
            assert!(answer.starts_with("HTTP/1.1 404"), "{target}: {answer}");
        }
        assert!(desktop.log.lock().await.is_empty());
    }

    #[tokio::test]
    async fn without_a_desktop_browser_the_subagent_is_told_why() {
        let relay = relay(None, IDLE);
        let (_, answer) = exchange(&relay, &relay.path(), b"").await;
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
        assert!(
            answer.contains("cannot start a browser for Antigravity"),
            "{answer}"
        );

        let desktop = desktop(None);
        let relay = self::relay(Some(desktop.client.clone()), IDLE);
        let (_, answer) = exchange(&relay, &relay.path(), b"").await;
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
        assert!(answer.contains("No browser was found."), "{answer}");
    }

    #[tokio::test]
    async fn an_invalid_endpoint_is_not_connected_to() {
        let desktop = desktop(Some(AgentBrowserEndpoint {
            port: 9222,
            path: "/json/version".into(),
        }));
        let relay = relay(Some(desktop.client.clone()), IDLE);
        let (_, answer) = exchange(&relay, &relay.path(), b"").await;
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
        assert!(answer.contains("invalid browser endpoint"), "{answer}");
    }

    #[tokio::test]
    async fn a_quiet_browser_is_cut_off_and_released_once() {
        let (port, _) = browser().await;
        let desktop = desktop(Some(AgentBrowserEndpoint {
            port,
            path: "/devtools/browser/real-1".into(),
        }));
        let relay = relay(Some(desktop.client.clone()), Duration::from_millis(300));
        let (mut stream, _) = exchange(&relay, &relay.path(), b"").await;
        // Traffic keeps it, however long the connection stays open.
        for _ in 0..8 {
            stream.write_all(b"ping").await.unwrap();
            let mut echo = [0u8; 4];
            stream.read_exact(&mut echo).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let released =
            |log: &Vec<String>| log.iter().filter(|m| *m == "agentBrowser.release").count();
        assert_eq!(released(&*desktop.log.lock().await), 0);
        // Quiet, it is cut off, and the desktop is told once.
        let mut rest = [0u8; 16];
        let read = timeout(Duration::from_secs(3), stream.read(&mut rest))
            .await
            .expect("the quiet connection is cut")
            .unwrap();
        assert_eq!(read, 0);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(released(&*desktop.log.lock().await), 1);
        // A new connection starts the browser again, and is released again.
        let (again, answer) = exchange(&relay, &relay.path(), b"").await;
        assert!(answer.starts_with("HTTP/1.1 101"), "{answer}");
        drop(again);
        tokio::time::sleep(Duration::from_millis(800)).await;
        let log = desktop.log.lock().await.clone();
        assert_eq!(released(&log), 2, "{log:?}");
        assert_eq!(
            log.iter().filter(|m| *m == "agentBrowser.ensure").count(),
            2,
            "{log:?}"
        );
    }

    #[test]
    fn the_port_file_is_written_as_chrome_writes_it() {
        let home = tempfile::tempdir().unwrap();
        let folder = folder(home.path());
        assert!(folder.ends_with(".gemini/antigravity-synchord/browser"));
        write_port_file(&folder, 43123, "/devtools/browser/synchord-abc").unwrap();
        let written =
            std::fs::read_to_string(folder.join("google-chrome/DevToolsActivePort")).unwrap();
        assert_eq!(written, "43123\n/devtools/browser/synchord-abc");
        let win_written = std::fs::read_to_string(
            folder
                .join("Google")
                .join("Chrome")
                .join("User Data")
                .join("DevToolsActivePort"),
        )
        .unwrap();
        assert_eq!(win_written, "43123\n/devtools/browser/synchord-abc");
        assert_eq!(
            std::fs::read_to_string(folder.join("agy-node.cmd")).unwrap(),
            "@node.exe %*\r\n"
        );
        let shim = std::fs::read_to_string(folder.join("chrome-devtools-mcp-shim.cjs")).unwrap();
        assert!(shim.contains("env.LOCALAPPDATA = __dirname;"));
        assert!(shim.contains("chrome-devtools-mcp@latest"));
        assert!(shim.contains("npx-cli.js"));
        // Written again with a new port, whole.
        write_port_file(&folder, 43124, "/devtools/browser/synchord-abc").unwrap();
        let written =
            std::fs::read_to_string(folder.join("google-chrome/DevToolsActivePort")).unwrap();
        assert_eq!(written, "43124\n/devtools/browser/synchord-abc");
        let win_written = std::fs::read_to_string(
            folder
                .join("Google")
                .join("Chrome")
                .join("User Data")
                .join("DevToolsActivePort"),
        )
        .unwrap();
        assert_eq!(win_written, "43124\n/devtools/browser/synchord-abc");

        let unix_env = env_vars(false, &folder, Some("C:\\Windows".as_ref()), None);
        assert_eq!(unix_env.len(), 2);
        assert_eq!(unix_env[0].0, "CHROME_CONFIG_HOME");
        assert_eq!(unix_env[1].0, "AGY_BROWSER_ACTIVE_PORT_FILE");

        let win_env = env_vars(true, &folder, Some("C:\\Windows\\System32".as_ref()), None);
        assert_eq!(win_env.len(), 4);
        assert_eq!(win_env[2].0, "CHROME_DEVTOOLS_MCP_JS");
        assert_eq!(
            win_env[2].1,
            folder.join("chrome-devtools-mcp-shim.cjs").into_os_string()
        );
        assert_eq!(win_env[3].0, "PATH");
        assert_eq!(
            win_env[3].1.to_string_lossy(),
            format!("{};C:\\Windows\\System32", folder.display())
        );

        let win_custom = env_vars(
            true,
            &folder,
            Some("C:\\Windows".as_ref()),
            Some("C:\\custom\\mcp.js".as_ref()),
        );
        assert_eq!(win_custom.len(), 5);
        assert_eq!(win_custom[2].0, "CHROME_DEVTOOLS_MCP_JS");
        assert_eq!(
            win_custom[2].1,
            folder.join("chrome-devtools-mcp-shim.cjs").into_os_string()
        );
        assert_eq!(win_custom[3].0, "SYNCHORD_CHROME_DEVTOOLS_MCP_JS");
        assert_eq!(win_custom[3].1, "C:\\custom\\mcp.js");
        assert!(CLEARED_ENV.contains(&"AGY_BROWSER_WS_URL"));
        assert!(CLEARED_ENV.contains(&"CHROME_DEVTOOLS_MCP_JS"));
    }

    #[test]
    fn only_a_get_names_a_target() {
        assert_eq!(
            request_target(b"GET /devtools/browser/x HTTP/1.1\r\n\r\n").as_deref(),
            Some("/devtools/browser/x")
        );
        assert_eq!(
            request_target(b"POST /devtools/browser/x HTTP/1.1\r\n\r\n"),
            None
        );
        let value: Value = serde_json::to_value(AgentBrowserEndpoint {
            port: 1,
            path: "/devtools/browser/a".into(),
        })
        .unwrap();
        assert_eq!(value, json!({"port":1,"path":"/devtools/browser/a"}));
    }
}

#[cfg(test)]
#[test]
fn browser_metadata_replacement_survives_process_kills() {
    crate::state_crash_tests::file(|root, generation| {
        let path = root.join("DevToolsActivePort");
        write_atomic(&path, format!("9222\n/{generation}").as_bytes()).unwrap();
        path
    });
}
