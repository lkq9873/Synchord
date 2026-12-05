use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use synchord_protocol::{
    AgentKind, RpcClient, RpcInbound, RpcInbox, connect_rpc, connect_rpc_allow_missing_version,
};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::process_tree::ProcessTree;

/// Replayed history kept at most; a longer replay is cut, not held in memory.
const MAX_UPDATES: usize = 4096;
const MAX_UPDATE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(super) struct UpdateTail {
    updates: std::collections::VecDeque<(Value, usize)>,
    bytes: usize,
    cut: bool,
}

impl UpdateTail {
    pub(super) fn push(&mut self, mut value: Value) {
        self.cut |= super::tail::clip(&mut value);
        let mut size = serde_json::to_vec(&value).map_or(MAX_UPDATE_BYTES + 1, |v| v.len());
        if size > MAX_UPDATE_BYTES {
            self.cut = true;
            // Preserve the position of a display item even when its structure
            // cannot fit. This connection never executes the native payload.
            value = json!({
                "sessionId": value.get("sessionId").and_then(Value::as_str),
                "update": {"sessionUpdate":"agent_message_chunk", "content":{
                    "type":"text", "text":"[Native display item omitted: preview budget]"
                }}
            });
            size = serde_json::to_vec(&value)
                .expect("bounded placeholder")
                .len();
        }
        self.updates.push_back((value, size));
        self.bytes += size;
        while self.updates.len() > MAX_UPDATES || self.bytes > MAX_UPDATE_BYTES {
            let (_, size) = self.updates.pop_front().expect("over-budget updates");
            self.bytes -= size;
            self.cut = true;
        }
    }

    pub(super) fn take(&mut self) -> (Vec<Value>, bool) {
        self.bytes = 0;
        (
            std::mem::take(&mut self.updates)
                .into_iter()
                .map(|(v, _)| v)
                .collect(),
            std::mem::take(&mut self.cut),
        )
    }
}

/// A short-lived metadata connection. Never starts, resumes or submits a turn.
pub(super) struct HistoryReader {
    pub(super) rpc: RpcClient,
    child: ProcessTree,
    pump: JoinHandle<()>,
    /// Asks the pump for the `session/update` notifications it has kept.
    flush: mpsc::Sender<oneshot::Sender<(Vec<Value>, bool)>>,
}

/// Drain the reader's inbox as it fills -- a replay larger than the inbound
/// queue must not stall the reader -- keeping `session/update` notifications
/// in order. A flush first takes everything already queued: notifications
/// sent before an answer are queued before that answer is delivered.
async fn pump(
    rpc: RpcClient,
    mut inbox: RpcInbox,
    mut flushes: mpsc::Receiver<oneshot::Sender<(Vec<Value>, bool)>>,
) {
    let mut updates = UpdateTail::default();
    let handle = |message: RpcInbound, updates: &mut UpdateTail| {
        match message {
            RpcInbound::Notification(notification) if notification.method == "session/update" => {
                updates.push(notification.params);
                None
            }
            // History viewing never acquires another client's approval or input.
            RpcInbound::Request(request) => Some(request.id),
            _ => None,
        }
    };
    loop {
        tokio::select! {
            message = inbox.recv() => {
                let Some(message) = message else { break };
                if let Some(id) = handle(message, &mut updates) {
                    let _ = rpc.respond_error(id, -32601, "Read-only history connection").await;
                }
            }
            flush = flushes.recv() => {
                let Some(reply) = flush else { break };
                while let Some(message) = inbox.try_recv() {
                    if let Some(id) = handle(message, &mut updates) {
                        let _ = rpc.respond_error(id, -32601, "Read-only history connection").await;
                    }
                }
                let _ = reply.send(updates.take());
            }
        }
    }
}

impl HistoryReader {
    pub(super) async fn launch(agent: AgentKind) -> Result<Self, String> {
        Self::launch_as(agent, None, None).await
    }

    pub(super) async fn launch_with_home(
        agent: AgentKind,
        home: Option<&std::path::Path>,
    ) -> Result<Self, String> {
        Self::launch_as(agent, home, None).await
    }

    /// A Grok Build reader in one of its sandboxes, which is where 2.x keeps
    /// the conversations made in it.
    pub(super) async fn launch_grok(sandbox: Option<&str>) -> Result<Self, String> {
        Self::launch_as(AgentKind::Grok, None, sandbox).await
    }

    async fn launch_as(
        agent: AgentKind,
        home: Option<&std::path::Path>,
        sandbox: Option<&str>,
    ) -> Result<Self, String> {
        // The kind comes from the request: check it before naming a launch,
        // which a removed Agent does not have.
        if !matches!(agent, AgentKind::Muse | AgentKind::Codex | AgentKind::Grok) {
            return Err("This Agent has no RPC history reader".into());
        }
        let launch = crate::agent_registry::launch_for(agent);
        let args = match agent {
            AgentKind::Muse => &["serve"][..],
            _ => launch.args,
        };
        // Its own process group: `codex` is a launcher, and the app-server it
        // starts goes only with the group (see `process_tree`).
        let mut command = Command::new(&launch.command);
        if let Some(sandbox) = sandbox {
            command
                .args(["--sandbox", sandbox])
                .env("GROK_SANDBOX", sandbox);
        }
        command
            .args(args)
            .env("MUSE_NO_AUTO_UPDATE", "1")
            .envs([crate::grok_update::no_self_update()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(home) = home {
            command
                .env("HOME", home)
                .env("USERPROFILE", home)
                .env("CODEX_HOME", home.join(".codex"))
                .env("XDG_CONFIG_HOME", home.join(".config"))
                .env("XDG_CACHE_HOME", home.join(".cache"))
                .current_dir(home);
        }
        let mut child = ProcessTree::spawn(&mut command)
            .map_err(|error| format!("Cannot start the {} history reader: {error}", launch.name))?;
        let stdout = child.stdout().ok_or("Missing history reader stdout")?;
        let stdin = child.stdin().ok_or("Missing history reader stdin")?;
        let (rpc, inbox) = if agent == AgentKind::Codex {
            connect_rpc_allow_missing_version(stdout, stdin)
        } else {
            connect_rpc(stdout, stdin)
        };
        let (flush, flushes) = mpsc::channel(1);
        let pump = tokio::spawn(pump(rpc.clone(), inbox, flushes));
        let reader = Self {
            rpc,
            child,
            pump,
            flush,
        };
        let mut params =
            json!({"clientInfo":{"name":"synchord","version":env!("CARGO_PKG_VERSION")}});
        if agent == AgentKind::Codex {
            params["capabilities"] = json!({"experimentalApi":true,"requestAttestation":false});
        }
        if agent == AgentKind::Grok {
            // ACP's own handshake.
            params = json!({"protocolVersion":1,"clientCapabilities":{}});
        }
        let initialized = tokio::time::timeout(
            Duration::from_secs(15),
            reader.rpc.call("initialize", params),
        )
        .await
        .map_err(|_| format!("{} history initialization timed out", launch.name))?
        .map_err(|error| format!("{} history initialization failed: {error}", launch.name))?;
        if agent == AgentKind::Muse
            && initialized
                .pointer("/schema/version")
                .and_then(serde_json::Value::as_u64)
                != Some(1)
        {
            return Err("Muse Code returned an unsupported history protocol version".into());
        }
        if agent != AgentKind::Grok {
            reader
                .rpc
                .notify("initialized", json!({}))
                .await
                .map_err(|error| error.to_string())?;
        }
        Ok(reader)
    }

    /// The `session/update` notifications received so far, in order, and
    /// whether the replay was cut at its limit.
    pub(super) async fn updates(&self) -> Result<(Vec<Value>, bool), String> {
        let (reply, answer) = oneshot::channel();
        self.flush
            .send(reply)
            .await
            .map_err(|_| "The history reader stopped".to_owned())?;
        answer
            .await
            .map_err(|_| "The history reader stopped".to_owned())
    }

    pub(super) async fn close(mut self) {
        self.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

impl Drop for HistoryReader {
    fn drop(&mut self) {
        self.pump.abort();
        self.child.start_kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_replay_drains_to_the_latest_updates_and_resets_between_loads() {
        let mut tail = UpdateTail::default();
        for i in 0..5000 {
            tail.push(json!({"update":{"sessionUpdate":"agent_message_chunk",
                "content":{"type":"text","text":format!("reply-{i}")}}}));
        }
        let (updates, cut) = tail.take();
        assert!(cut);
        assert_eq!(updates.len(), MAX_UPDATES);
        assert_eq!(
            updates.last().unwrap()["update"]["content"]["text"],
            "reply-4999"
        );
        assert_eq!(tail.take(), (Vec::new(), false));
    }
}
