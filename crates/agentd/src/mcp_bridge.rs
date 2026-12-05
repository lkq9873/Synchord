//! Session-scoped stdio MCP servers inside the service, reached over
//! authenticated loopback by the `agentd --browser-mcp` tunnel an Agent starts
//! from its MCP configuration. Each server serves one set of Synchord tools
//! (the browser bridge, the team tool) and executes nothing itself: its tools
//! decide what a call does.
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
};
use synchord_protocol::{RpcInbound, connect_rpc};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{Mutex, Semaphore, watch},
};

pub(crate) const ADDRESS: &str = "SYNCHORD_BROWSER_ADDRESS";
pub(crate) const TOKEN: &str = "SYNCHORD_BROWSER_TOKEN";
pub(crate) const ENV_PREFIX: &str = "SYNCHORD_MCP_";

/// Environment variable names `(address, token)` for a named MCP tunnel
/// (`agentd --browser-mcp <channel>`), or the default pair when unnamed.
pub(crate) fn env_vars(channel: Option<&str>) -> Result<(String, String), String> {
    let Some(name) = channel else {
        return Ok((ADDRESS.to_owned(), TOKEN.to_owned()));
    };
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err("Invalid MCP channel name".into());
    }
    let key = name.to_ascii_uppercase();
    Ok((
        format!("{ENV_PREFIX}{key}_ADDRESS"),
        format!("{ENV_PREFIX}{key}_TOKEN"),
    ))
}

/// Moves every server's loopback address and token out of Claude Code's
/// `--mcp-config` JSON and into distinct environment variables for the
/// `claude` process to pass to its stdio MCP children, so no channel
/// credential appears in process arguments (`/proc/<pid>/cmdline` or Windows
/// command lines).
pub(crate) fn split_claude_config(
    servers: &mut serde_json::Map<String, Value>,
) -> Vec<(String, String)> {
    let mut env_pairs = Vec::new();
    for (name, entry) in servers.iter_mut() {
        let Some(object) = entry.as_object_mut() else {
            continue;
        };
        let Ok((address_var, token_var)) = env_vars(Some(name)) else {
            continue;
        };
        let Some(env) = object.remove("env") else {
            continue;
        };
        let Some(address) = env.get(ADDRESS).and_then(Value::as_str) else {
            continue;
        };
        let Some(token) = env.get(TOKEN).and_then(Value::as_str) else {
            continue;
        };
        env_pairs.push((address_var, address.to_owned()));
        env_pairs.push((token_var, token.to_owned()));
        object.insert("args".into(), json!(["--browser-mcp", name]));
    }
    env_pairs
}

pub(crate) type CallFuture = Pin<Box<dyn Future<Output = Value> + Send>>;

/// What ends a call besides its own result: the client going away, the server
/// closing, or the client cancelling this request.
pub(crate) struct CallSignals {
    pub(crate) disconnected: watch::Receiver<bool>,
    pub(crate) stopped: watch::Receiver<bool>,
    pub(crate) cancelled: watch::Receiver<bool>,
}

impl CallSignals {
    /// Whether the call is already over before it began.
    pub(crate) fn ended(&self) -> bool {
        *self.disconnected.borrow() || *self.stopped.borrow() || *self.cancelled.borrow()
    }
}

/// The tools one server serves.
pub(crate) trait McpTools: Send + Sync + 'static {
    /// `serverInfo.name` in the initialize answer.
    fn server_name(&self) -> &'static str;
    /// The `tools/list` answer's tools.
    fn tools(&self) -> Value;
    /// A `tools/call` result, including a refusal as `isError`.
    fn call(self: Arc<Self>, params: Value, signals: CallSignals) -> CallFuture;
}

/// Refusals and failures, in the shape of a tool result.
pub(crate) fn failure(message: &str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":message}]})
}

/// One running server. Dropping it, or `close`, stops it and ends its calls.
pub(crate) struct McpBridge {
    config: Value,
    nonce: String,
    stop: watch::Sender<bool>,
}

impl Drop for McpBridge {
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

impl McpBridge {
    pub(crate) async fn start(
        tools: Arc<dyn McpTools>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let config = json!({"type":"stdio", "command":std::env::current_exe()?,
            "args":["--browser-mcp"], "env":{ADDRESS:address.to_string(),TOKEN:token}});
        let (stop, mut stopped) = watch::channel(false);
        tokio::spawn(async move {
            let connections = Arc::new(Semaphore::new(4));
            loop {
                let stream = tokio::select! { biased; _ = stopped.changed() => break,
                accepted = listener.accept() => match accepted { Ok((stream, _)) => stream, Err(_) => break } };
                let Ok(permit) = connections.clone().try_acquire_owned() else {
                    continue;
                };
                let (tools, token, stopped) = (tools.clone(), token.clone(), stopped.clone());
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = serve_connection(stream, tools, &token, stopped).await;
                });
            }
        });
        Ok(Self {
            config,
            nonce,
            stop,
        })
    }

    /// The stdio server entry an Agent's MCP configuration names.
    pub(crate) fn config(&self) -> &Value {
        &self.config
    }

    /// ACP takes the environment as an array of named pairs.
    pub(crate) fn acp_config(&self, name: &str) -> Value {
        let env: Vec<Value> = self.config["env"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| json!({"name": name, "value": value}))
            .collect();
        json!({"name": name, "command": self.config["command"],
            "args": self.config["args"], "env": env})
    }

    /// MSP takes the environment as a map and a startup mode for each server.
    pub(crate) fn msp_config(&self) -> Value {
        json!({"transport": "stdio", "command": self.config["command"],
            "args": self.config["args"], "env": self.config["env"], "mode": "optional"})
    }

    /// Unique server name for Antigravity per-conversation MCP (`serverName`),
    /// stable for this bridge's lifetime and distinct across restarts/reopens.
    pub(crate) fn antigravity_server_name(&self, base: &str) -> String {
        format!("{base}-{}", self.nonce)
    }

    /// Antigravity `McpServerSpec` for `customizationDiscovery.mcp.servers`.
    pub(crate) fn antigravity_config(&self, base: &str) -> (String, Value) {
        let server_name = self.antigravity_server_name(base);
        (
            server_name.clone(),
            json!({
                "serverName": server_name,
                "command": self.config["command"],
                "args": self.config["args"],
                "env": self.config["env"],
                "skipToolNamePrefix": true,
                "forceAllToolsEager": true,
            }),
        )
    }

    pub(crate) fn is_open(&self) -> bool {
        !*self.stop.borrow()
    }

    pub(crate) fn close(&self) {
        self.stop.send_replace(true);
    }
}

async fn serve_connection(
    stream: TcpStream,
    tools: Arc<dyn McpTools>,
    token: &str,
    mut stopped: watch::Receiver<bool>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let mut auth = String::new();
    // The line is the completion. A clock here drops a child that a busy
    // machine has not scheduled yet; the child exiting, or this server
    // stopping, ends a peer that never authenticates.
    if *stopped.borrow() {
        return Err("MCP server stopped".into());
    }
    let mut limited = (&mut reader).take(1024);
    let read = tokio::select! {
        biased;
        _ = stopped.changed() => None,
        result = limited.read_line(&mut auth) => Some(result?),
    };
    let Some(read) = read else {
        return Err("MCP server stopped".into());
    };
    if read == 0 {
        return Err("MCP authentication failed".into());
    }
    let supplied: Value = serde_json::from_str(&auth)?;
    if supplied["token"].as_str() != Some(token) {
        return Err("MCP authentication failed".into());
    }
    write.write_all(b"ok\n").await?;
    let (client, mut inbox) = connect_rpc(reader, write);
    let (disconnected, _) = watch::channel(false);
    let pending = Arc::new(Mutex::new(HashMap::<String, watch::Sender<bool>>::new()));
    let mut seen = HashSet::new();
    let mut initialized = false;
    loop {
        let inbound = tokio::select! { biased; _ = stopped.changed() => break, inbound = inbox.recv() => match inbound { Some(value) => value, None => break } };
        match inbound {
            RpcInbound::Request(request) => {
                let key = serde_json::to_string(&request.id)?;
                if seen.len() >= 4096 || !seen.insert(key.clone()) {
                    client
                        .respond_error(
                            request.id,
                            -32600,
                            "Duplicate request ID or connection request limit reached",
                        )
                        .await?;
                    continue;
                }
                match request.method.as_str() {
                    "initialize" if !initialized => {
                        initialized = true;
                        let offered = request.params["protocolVersion"].as_str().unwrap_or("");
                        let version = if ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"]
                            .contains(&offered)
                        {
                            offered
                        } else {
                            "2025-11-25"
                        };
                        client.respond_success(request.id, json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":tools.server_name(),"version":env!("CARGO_PKG_VERSION")}})).await?;
                    }
                    "ping" => client.respond_success(request.id, json!({})).await?,
                    "tools/list" if initialized => {
                        client
                            .respond_success(request.id, json!({"tools":tools.tools()}))
                            .await?
                    }
                    "tools/call" if initialized => {
                        let (cancel, cancelled) = watch::channel(false);
                        {
                            let mut calls = pending.lock().await;
                            if calls.len() >= 8 {
                                client
                                    .respond_success(request.id, failure("Too many pending calls."))
                                    .await?;
                                continue;
                            }
                            calls.insert(key.clone(), cancel);
                        }
                        let signals = CallSignals {
                            disconnected: disconnected.subscribe(),
                            stopped: stopped.clone(),
                            cancelled,
                        };
                        let (tools, client, pending) =
                            (tools.clone(), client.clone(), pending.clone());
                        tokio::spawn(async move {
                            let result = tools.call(request.params, signals).await;
                            let _ = client.respond_success(request.id, result).await;
                            pending.lock().await.remove(&key);
                        });
                    }
                    _ => {
                        client
                            .respond_error(
                                request.id,
                                -32601,
                                "Unsupported MCP method or missing initialization",
                            )
                            .await?
                    }
                }
            }
            RpcInbound::Notification(n) if n.method == "notifications/cancelled" => {
                let key = n
                    .params
                    .get("requestId")
                    .map(Value::to_string)
                    .unwrap_or_default();
                if let Some(cancel) = pending.lock().await.get(&key) {
                    cancel.send_replace(true);
                }
            }
            _ => {}
        }
    }
    disconnected.send_replace(true);
    Ok(())
}

/// MCP child process: no durable store, accounts, discovery, browser or model.
/// It authenticates to the owning service's loopback server and copies bytes.
pub(crate) async fn serve_stdio(
    channel: Option<&str>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (address_var, token_var) = env_vars(channel)?;
    let address: SocketAddr = std::env::var(&address_var)?.parse()?;
    if !address.ip().is_loopback() {
        return Err("MCP endpoint must be loopback".into());
    }
    let token = std::env::var(&token_var)?;
    if token.len() != 64 {
        return Err("Invalid MCP token".into());
    }
    // Connected, or refused. A clock here exits a child whose listener is
    // still being scheduled; a dead listener refuses the connection.
    let stream = TcpStream::connect(address).await?;
    let (read, mut write) = stream.into_split();
    write
        .write_all(format!("{}\n", json!({"token":token})).as_bytes())
        .await?;
    let mut reader = BufReader::new(read);
    let mut response = String::new();
    let read = (&mut reader).take(16).read_line(&mut response).await?;
    if read == 0 || response != "ok\n" {
        return Err("MCP authentication failed".into());
    }
    let (mut stdin, mut stdout) = (tokio::io::stdin(), tokio::io::stdout());
    tokio::select! {
        result = tokio::io::copy(&mut stdin, &mut write) => { result?; }
        result = async { tokio::io::copy(&mut reader, &mut stdout).await?; stdout.flush().await } => { result?; }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod testing {
    //! Connect the way `agentd --browser-mcp` does, and speak MCP.
    use super::*;
    use synchord_protocol::{RpcClient, RpcInbox};

    pub(crate) fn endpoint(bridge: &McpBridge) -> (SocketAddr, String) {
        let env = &bridge.config()["env"];
        (
            env[ADDRESS].as_str().unwrap().parse().unwrap(),
            env[TOKEN].as_str().unwrap().to_owned(),
        )
    }

    pub(crate) async fn connect(bridge: &McpBridge) -> (RpcClient, RpcInbox) {
        let (address, token) = endpoint(bridge);
        let stream = TcpStream::connect(address).await.unwrap();
        let (read, mut write) = stream.into_split();
        write
            .write_all(format!("{}\n", json!({"token":token})).as_bytes())
            .await
            .unwrap();
        let mut reader = BufReader::new(read);
        let mut greeting = String::new();
        reader.read_line(&mut greeting).await.unwrap();
        assert_eq!(greeting, "ok\n");
        connect_rpc(reader, write)
    }

    pub(crate) async fn initialized(bridge: &McpBridge) -> (RpcClient, RpcInbox) {
        let (client, inbox) = connect(bridge).await;
        let answer = client
            .call("initialize", json!({"protocolVersion":"2025-06-18"}))
            .await
            .unwrap();
        assert_eq!(answer["protocolVersion"], "2025-06-18");
        (client, inbox)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyTools;

    impl McpTools for DummyTools {
        fn server_name(&self) -> &'static str {
            "dummy"
        }
        fn tools(&self) -> Value {
            json!([])
        }
        fn call(self: Arc<Self>, _params: Value, _signals: CallSignals) -> CallFuture {
            Box::pin(async { json!({"isError": false, "content": []}) })
        }
    }

    #[test]
    fn env_vars_validates_channel_names_and_defaults_when_unnamed() {
        assert_eq!(
            env_vars(None).unwrap(),
            (ADDRESS.to_owned(), TOKEN.to_owned())
        );
        assert_eq!(
            env_vars(Some("synchord_browser")).unwrap(),
            (
                "SYNCHORD_MCP_SYNCHORD_BROWSER_ADDRESS".to_owned(),
                "SYNCHORD_MCP_SYNCHORD_BROWSER_TOKEN".to_owned(),
            )
        );
        for bad in ["", "../escape", "bad-dash", "space name", &"a".repeat(65)] {
            assert!(env_vars(Some(bad)).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn split_claude_config_moves_all_channel_credentials_out_of_config_json() {
        let browser = McpBridge::start(Arc::new(DummyTools)).await.unwrap();
        let windows = McpBridge::start(Arc::new(DummyTools)).await.unwrap();
        let (browser_addr, browser_token) = testing::endpoint(&browser);
        let (windows_addr, windows_token) = testing::endpoint(&windows);

        let mut servers = serde_json::Map::new();
        servers.insert("synchord_browser".into(), browser.config().clone());
        servers.insert("synchord_windows".into(), windows.config().clone());

        let env_pairs = split_claude_config(&mut servers);
        let serialized = json!({"mcpServers": servers}).to_string();
        assert!(!serialized.contains(ADDRESS), "{serialized}");
        assert!(!serialized.contains(TOKEN), "{serialized}");
        assert!(!serialized.contains(&browser_token), "{serialized}");
        assert!(!serialized.contains(&windows_token), "{serialized}");
        assert!(
            !serialized.contains(&browser_addr.to_string()),
            "{serialized}"
        );
        assert!(
            !serialized.contains(&windows_addr.to_string()),
            "{serialized}"
        );
        assert!(servers["synchord_browser"].get("env").is_none());
        assert!(servers["synchord_windows"].get("env").is_none());
        assert_eq!(
            servers["synchord_browser"]["args"],
            json!(["--browser-mcp", "synchord_browser"])
        );
        assert_eq!(
            servers["synchord_windows"]["args"],
            json!(["--browser-mcp", "synchord_windows"])
        );

        let env_map: HashMap<String, String> = env_pairs.into_iter().collect();
        assert_eq!(
            env_map.get("SYNCHORD_MCP_SYNCHORD_BROWSER_ADDRESS"),
            Some(&browser_addr.to_string())
        );
        assert_eq!(
            env_map.get("SYNCHORD_MCP_SYNCHORD_BROWSER_TOKEN"),
            Some(&browser_token)
        );
        assert_eq!(
            env_map.get("SYNCHORD_MCP_SYNCHORD_WINDOWS_ADDRESS"),
            Some(&windows_addr.to_string())
        );
        assert_eq!(
            env_map.get("SYNCHORD_MCP_SYNCHORD_WINDOWS_TOKEN"),
            Some(&windows_token)
        );
    }
}
