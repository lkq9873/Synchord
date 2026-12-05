//! One Agent process shared by the conversations it can serve at once, as
//! Codex's own desktop runs one app-server: every Codex conversation, and Grok Build's per
//! permission mode, and per folder where it may be confined to one.
//!
//! What a conversation sets is set in its own thread (Codex) or session (Grok
//! Build), and what the process sends about one names it (`threadId`,
//! `sessionId`), so conversations can share it. The host routes by that name:
//! a conversation gets its own traffic and its subagents' (a Codex subagent's
//! `thread/started` names its parent in `parentThreadId`), and what names no
//! thread or session goes to every conversation, as each process used to send
//! it to its own.
//!
//! The process lives while any conversation holds it. A conversation that
//! closes stops its own work first, which ended with its own process before,
//! and lets go of its thread or session; the last one to close ends the
//! process. If the process ends on its own, every conversation on it is told
//! its Agent exited, and the next one to start starts a new process and
//! resumes there.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use synchord_protocol::{InboundRoute, RpcClient, RpcInbound, connect_rpc_routed};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Mutex, mpsc, watch};
use tokio::time::{sleep, timeout};

use crate::agent_registry::read_version;
use crate::process_tree::ProcessTree;

type Error = Box<dyn std::error::Error + Send + Sync>;

const STDERR_TAIL_LINES: usize = 8;
/// How long the process has to exit on its own once its input ends; Codex's
/// measured 0.2 s. It is then killed with its group.
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// Traffic for a thread no conversation holds waits this long: a thread just
/// started or resumed, whose conversation claims it once the answer arrives,
/// or a subagent whose parent is not known yet.
const UNCLAIMED_WAIT: Duration = Duration::from_secs(60);
const UNCLAIMED_THREADS: usize = 64;
const UNCLAIMED_MESSAGES: usize = 512;
const METHOD_NOT_FOUND: i32 = -32601;
const NOBODY_HOLDS_IT: i32 = -32603;

/// Grok's client-hook callback. Measured on 1.0.52: the wire method is
/// `_x.ai/hooks/run` (a response to `x.ai/hooks/run` does not answer it).
/// A JSON-RPC error fails open and the tool runs. `decision: deny` holds,
/// including under `--always-approve`. `ask` and an empty object do not.
/// `stop` and `subagent_stop` are not tool gates; denying those would end
/// the turn, so they continue.
pub(crate) fn grok_client_hook_result(method: &str, params: &Value) -> Option<Value> {
    if method != "_x.ai/hooks/run" && method != "x.ai/hooks/run" {
        return None;
    }
    let event = params
        .get("hookEventName")
        .and_then(Value::as_str)
        .unwrap_or("pre_tool_use");
    Some(match event {
        "stop" | "subagent_stop" => json!({}),
        _ => json!({
            "decision": "deny",
            "reason": "Synchord does not run this client hook"
        }),
    })
}

/// What a conversation receives: its thread's and its subagents' traffic,
/// and what names no thread.
pub(crate) type Inbox = mpsc::UnboundedReceiver<RpcInbound>;

/// How to start a shared process, and which conversations share it.
pub(crate) struct HostSpec {
    /// Conversations with the same key share a process: the Agent, and for
    /// Grok Build what it fixes per process, such as the permission mode and
    /// the web-search flag, and the folder where it may be confined to one.
    pub(crate) key: String,
    /// The executable, as the caller resolves it.
    pub(crate) command: OsString,
    pub(crate) args: Vec<String>,
    pub(crate) env: Vec<(String, String)>,
    /// The folder the process starts in, where that matters: Grok Build's
    /// sandbox takes it for the workspace. Otherwise it is this service's.
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) initialize: Value,
    /// Codex's app-server leaves `jsonrpc` out of what it sends.
    pub(crate) lenient: bool,
    /// Codex expects `initialized` after `initialize`; ACP does not.
    pub(crate) initialized_notification: bool,
    /// Codex can say whose subagent an unknown thread is (`thread/read`).
    pub(crate) find_parents: bool,
    /// What a failed `initialize` means, from its error and the last lines
    /// the process wrote.
    pub(crate) classify: fn(String, &[String]) -> Error,
}

pub(crate) struct SharedHost {
    pub(crate) rpc: RpcClient,
    pub(crate) version: String,
    /// The process's answer to `initialize`.
    pub(crate) initialized: Value,
    key: String,
    child: Mutex<ProcessTree>,
    router: Arc<Router>,
    /// The process's exit code once it has ended.
    exited: watch::Receiver<Option<Option<i32>>>,
    /// A Grok Build host is this service's own to History's holder check.
    _own_grok: Option<crate::native_history::grok::OwnHost>,
}

/// A hold on a shared process, for a conversation or a bounded control call.
///
/// It lets go of the process however the conversation ends: closed, dropped
/// without closing, or a launch given up -- including one cancelled
/// mid-way, as agentd's launch timeout does, whose future is simply dropped
/// and would otherwise hold the process for good.
pub(crate) struct Hold {
    host: Arc<SharedHost>,
    /// What the launch claimed, and the Agent's call to let go of it.
    claimed: std::sync::Mutex<Option<(String, &'static str, Value)>>,
    launched: std::sync::atomic::AtomicBool,
    released: std::sync::atomic::AtomicBool,
}

/// A native operation is about to return a new root thread. Its early traffic
/// must wait for that identity, even when only one conversation holds the host.
pub(crate) struct ThreadPreparation {
    router: Arc<Router>,
}

impl ThreadPreparation {
    fn new(router: Arc<Router>) -> Self {
        router.expect();
        Self { router }
    }
}

impl Drop for ThreadPreparation {
    fn drop(&mut self) {
        self.router.unexpect();
    }
}

impl Hold {
    pub(crate) fn host(&self) -> &Arc<SharedHost> {
        &self.host
    }

    /// Route `name`'s traffic to this conversation (see `SharedHost`); a
    /// launch that does not finish sends `let_go` for it.
    pub(crate) fn claim(&self, name: &str, let_go: (&'static str, Value)) -> Result<Inbox, String> {
        let inbox = self.host.router.claim(name)?;
        *self
            .claimed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) =
            Some((name.to_owned(), let_go.0, let_go.1));
        Ok(inbox)
    }

    /// `thread` is a subagent of this conversation's claimed session. Updates
    /// that arrived first are delivered now.
    pub(crate) fn adopt(&self, thread: &str, parent: &str) {
        self.host.router.adopt(thread, parent);
    }

    /// Let go of what `claim` routed, as a launch replacing it does.
    pub(crate) fn unclaim(&self) {
        if let Some((name, _, _)) = self
            .claimed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
        {
            self.host.router.unclaim(&name);
        }
    }

    /// Native admission completed. Control calls can finish admission without
    /// claiming a thread; neither kind of hold expects an unknown thread now.
    pub(crate) fn launched(&self) {
        if !self
            .launched
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            self.host.router.unexpect();
        }
    }

    /// The conversation closed: let go of its claim and of the process; the
    /// last conversation on it ends it. Once only.
    pub(crate) async fn release(&self) {
        if self
            .released
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        self.unclaim();
        self.host.release().await;
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if self.released.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let host = self.host.clone();
        let claimed = self
            .claimed
            .get_mut()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        let launched = self.launched.load(std::sync::atomic::Ordering::SeqCst);
        // Without a runtime the process is on its way out anyway.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        runtime.spawn(async move {
            if launched {
                if let Some((name, _, _)) = claimed {
                    host.router.unclaim(&name);
                }
                host.release().await;
            } else {
                host.forget(claimed).await;
            }
        });
    }
}

#[derive(Default)]
struct Slot {
    host: Option<Arc<SharedHost>>,
    /// Conversations holding `host`, and launches about to.
    holders: usize,
}

/// Each key's slot. Starting one Agent's process holds only its own slot.
static SLOTS: std::sync::Mutex<Vec<(String, Arc<Mutex<Slot>>)>> = std::sync::Mutex::new(Vec::new());

fn slot(key: &str) -> Arc<Mutex<Slot>> {
    let mut slots = SLOTS.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some((_, slot)) = slots.iter().find(|(held, _)| held == key) {
        return slot.clone();
    }
    let slot = Arc::new(Mutex::new(Slot::default()));
    slots.push((key.to_owned(), slot.clone()));
    slot
}

impl SharedHost {
    /// A hold on the running process for `spec`'s key, or on a new one.
    pub(crate) async fn acquire(spec: HostSpec) -> Result<Arc<Hold>, Error> {
        let slot = slot(&spec.key);
        let mut slot = slot.lock().await;
        let host = match slot.host.clone().filter(|host| host.running()) {
            Some(host) => {
                slot.holders += 1;
                host
            }
            None => {
                let host = Self::start(spec).await?;
                slot.host = Some(host.clone());
                slot.holders = 1;
                host
            }
        };
        host.router.expect();
        Ok(Arc::new(Hold {
            host,
            claimed: std::sync::Mutex::new(None),
            launched: std::sync::atomic::AtomicBool::new(false),
            released: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    /// A launch gives up, having claimed `claimed` (a thread or session) or
    /// nothing. Held by no one else, the process ends at once: a launch fails
    /// when the Agent misbehaves, which is no time to wait for it. Otherwise
    /// the Agent's own call to let go of the claim is sent, bounded, and the
    /// claim dropped.
    async fn forget(self: &Arc<Self>, claimed: Option<(String, &'static str, Value)>) {
        self.router.unexpect();
        let slot = slot(&self.key);
        let mut slot = slot.lock().await;
        let current = slot
            .host
            .as_ref()
            .is_some_and(|host| Arc::ptr_eq(host, self));
        if current && slot.holders <= 1 {
            slot.host = None;
            slot.holders = 0;
            drop(slot);
            if let Some((name, _, _)) = &claimed {
                self.router.unclaim(name);
            }
            let mut child = self.child.lock().await;
            child.start_kill();
            let _ = timeout(EXIT_GRACE, child.wait()).await;
            return;
        }
        if current {
            slot.holders -= 1;
        }
        drop(slot);
        if let Some((name, method, params)) = claimed {
            let _ = timeout(Duration::from_secs(2), self.rpc.call(method, params)).await;
            self.router.unclaim(&name);
        }
    }

    /// A conversation is done with the process; the last one ends it.
    async fn release(self: &Arc<Self>) {
        let slot = slot(&self.key);
        let mut slot = slot.lock().await;
        if !slot
            .host
            .as_ref()
            .is_some_and(|host| Arc::ptr_eq(host, self))
        {
            // Its process ended and another took its place: nothing is held.
            return;
        }
        slot.holders = slot.holders.saturating_sub(1);
        if slot.holders > 0 {
            return;
        }
        slot.host = None;
        drop(slot);
        // The process exits when its input ends, stopping what it runs. One
        // that does not in time is killed with its group, and so is anything
        // it leaves there.
        let _ = timeout(Duration::from_secs(1), self.rpc.close()).await;
        let mut child = self.child.lock().await;
        if timeout(EXIT_GRACE, child.wait()).await.is_err() {
            child.start_kill();
        }
    }

    pub(crate) fn running(&self) -> bool {
        self.exited.borrow().is_none()
    }

    /// Changes once the process has ended, to its exit code.
    pub(crate) fn exit(&self) -> watch::Receiver<Option<Option<i32>>> {
        self.exited.clone()
    }

    /// `name` is a conversation's own -- a fork, say -- never a subagent.
    pub(crate) fn root(&self, name: &str) {
        self.router.root(name);
    }

    /// Reserve a root whose ID is not known until a native call returns. The
    /// guard also releases the reservation on an RPC error or cancellation.
    pub(crate) fn prepare_thread(&self) -> ThreadPreparation {
        ThreadPreparation::new(self.router.clone())
    }

    /// `name` and its subagents, each with the turn it runs, if any.
    pub(crate) fn family(&self, name: &str) -> Vec<(String, Option<String>)> {
        self.router.family(name)
    }

    /// A root or subagent whose traffic still belongs to an open conversation.
    pub(crate) fn holds_thread(&self, name: &str) -> bool {
        self.router.routes().owners.contains_key(name)
    }

    /// The root turn of this exact active native turn, when the vendor names it.
    pub(crate) fn turn_root(&self, thread: &str, turn: &str) -> Option<String> {
        self.router.turn_root(thread, turn)
    }

    async fn start(spec: HostSpec) -> Result<Arc<Self>, Error> {
        let version = read_version(std::path::Path::new(&spec.command))
            .await
            .unwrap_or_else(|| "unknown".to_owned());
        let mut command = Command::new(&spec.command);
        command.args(&spec.args);
        for (name, value) in &spec.env {
            command.env(name, value);
        }
        if let Some(cwd) = &spec.cwd {
            // Started there, it would only say that some file is not there.
            if !cwd.is_dir() {
                return Err(
                    format!("The conversation's folder is not there: {}", cwd.display()).into(),
                );
            }
            command.current_dir(cwd);
        }
        // Its own process group: `codex` is a launcher, and the app-server it
        // starts goes only with the group (see `process_tree`).
        let mut child = ProcessTree::spawn(
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )?;
        // Registered before the process can open a conversation's files.
        let own_grok = spec
            .key
            .starts_with("grok")
            .then(|| crate::native_history::grok::OwnHost::register(&child))
            .flatten();
        let stdin = child.stdin().ok_or("the Agent's stdin was not piped")?;
        let stdout = child.stdout().ok_or("the Agent's stdout was not piped")?;
        let stderr = child.stderr().ok_or("the Agent's stderr was not piped")?;
        let router = Arc::new(Router::default());
        // Routed by the reader as each frame arrives, so a notification
        // reaches its conversation before a response that followed it on the
        // wire reaches its call -- the order one inbox per process kept.
        let routing: InboundRoute = {
            let router = router.clone();
            let find_parents = spec.find_parents;
            Arc::new(
                move |rpc: &RpcClient, inbound: Option<RpcInbound>| match inbound {
                    Some(inbound) => route(rpc, &router, inbound, find_parents),
                    None => router.close_all(),
                },
            )
        };
        let rpc = connect_rpc_routed(stdout, stdin, spec.lenient, routing);

        let stderr_tail = Arc::new(std::sync::Mutex::new(VecDeque::new()));
        let captured = stderr_tail.clone();
        let log_name = spec.key.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                eprintln!("[{log_name}] {line}");
                let mut tail = captured.lock().unwrap_or_else(|poison| poison.into_inner());
                if tail.len() == STDERR_TAIL_LINES {
                    tail.pop_front();
                }
                tail.push_back(line);
            }
        });

        let initialized = timeout(
            Duration::from_secs(20),
            rpc.call("initialize", spec.initialize.clone()),
        )
        .await;
        let answered = match initialized {
            Ok(Ok(answer)) => {
                if spec.initialized_notification {
                    rpc.notify("initialized", json!({}))
                        .await
                        .map(|_| answer)
                        .map_err(|error| -> Error { error.into() })
                } else {
                    Ok(answer)
                }
            }
            Ok(Err(error)) => {
                // The transport can see the end of its output just before the
                // stderr reader gets its last words, which explain the
                // failure: yield briefly so the reading is stable.
                sleep(Duration::from_millis(25)).await;
                let tail: Vec<String> = stderr_tail
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .iter()
                    .cloned()
                    .collect();
                Err((spec.classify)(error.to_string(), &tail))
            }
            Err(_) => Err(format!("{} initialize timed out", spec.key).into()),
        };
        let initialized = match answered {
            Ok(initialized) => initialized,
            Err(failure) => {
                child.start_kill();
                return Err(failure);
            }
        };

        let (exit_sender, exited) = watch::channel(None);
        let host = Arc::new(Self {
            rpc,
            version,
            initialized,
            key: spec.key,
            child: Mutex::new(child),
            router,
            exited,
            _own_grok: own_grok,
        });
        tokio::spawn(watch_exit(Arc::downgrade(&host), exit_sender));
        Ok(host)
    }
}

/// Tell every conversation once the process has ended.
async fn watch_exit(host: Weak<SharedHost>, exited: watch::Sender<Option<Option<i32>>>) {
    loop {
        sleep(Duration::from_millis(200)).await;
        let Some(host) = host.upgrade() else { return };
        let status = host.child.lock().await.try_wait();
        match status {
            Ok(None) => continue,
            Ok(Some(status)) => {
                let _ = exited.send(Some(status.code()));
            }
            Err(error) => {
                eprintln!("failed to poll {}: {error}", host.key);
                let _ = exited.send(Some(None));
            }
        }
        // A process that ended routes nothing more, and the next conversation
        // to start starts another.
        host.router.close_all();
        let slot = slot(&host.key);
        let mut slot = slot.lock().await;
        if slot
            .host
            .as_ref()
            .is_some_and(|held| Arc::ptr_eq(held, &host))
        {
            slot.host = None;
            slot.holders = 0;
        }
        return;
    }
}

/// Deliver one frame the process sent, on its reader: it must not block, so
/// what needs an answer is answered from a task of its own.
fn route(rpc: &RpcClient, router: &Arc<Router>, inbound: RpcInbound, find_parents: bool) {
    let now = Instant::now();
    for request in router.expire(now) {
        let rpc = rpc.clone();
        tokio::spawn(async move {
            let _ = rpc
                .respond_error(
                    request.id,
                    NOBODY_HOLDS_IT,
                    "No conversation holds this thread or session".to_owned(),
                )
                .await;
        });
    }
    match router.deliver(inbound, now) {
        Delivery::Done => {}
        Delivery::Unanswerable(request) => {
            let rpc = rpc.clone();
            tokio::spawn(async move {
                // A sign-in card nobody can show is declined, so the shell
                // does not keep waiting and does not open the address itself.
                if request.method == "_x.ai/mcp/elicit" {
                    let _ = rpc
                        .respond_success(request.id, json!({"action": "cancel"}))
                        .await;
                    return;
                }
                // A hook callback that names no session still has to be
                // denied. Method-not-found is how Grok fails that deny open.
                if let Some(result) = grok_client_hook_result(&request.method, &request.params) {
                    let _ = rpc.respond_success(request.id, result).await;
                    return;
                }
                let _ = rpc
                    .respond_error(
                        request.id,
                        METHOD_NOT_FOUND,
                        format!("unsupported callback: {}", request.method),
                    )
                    .await;
            });
        }
        Delivery::Find(_) if !find_parents => {}
        Delivery::Find(thread) => {
            // A thread nobody holds: a subagent whose start this process did
            // not see (its parent was resumed while it ran), or one just
            // started. Codex knows its parent.
            let rpc = rpc.clone();
            let router = router.clone();
            tokio::spawn(async move {
                let read = timeout(
                    Duration::from_secs(10),
                    rpc.call(
                        "thread/read",
                        json!({"threadId": thread, "includeTurns": false}),
                    ),
                )
                .await;
                if let Ok(Ok(read)) = read
                    && let Some(parent) = read
                        .pointer("/thread/parentThreadId")
                        .and_then(Value::as_str)
                {
                    router.adopt(&thread, parent);
                }
            });
        }
    }
}

enum Delivery {
    Done,
    /// A callback that names no thread: nobody can answer it.
    Unanswerable(synchord_protocol::RpcRequest),
    /// Held for a thread nobody holds yet; ask Codex whose it is.
    Find(String),
}

#[derive(Default)]
struct Router {
    routes: std::sync::Mutex<Routes>,
}

struct NativeTurn {
    id: String,
    /// Codex v2 propagates the root's original turn through its descendants.
    root: Option<String>,
}

#[derive(Default)]
struct Routes {
    /// Each conversation's inbox, by its own thread.
    inboxes: HashMap<String, mpsc::UnboundedSender<RpcInbound>>,
    /// The conversation thread each routed thread belongs to: itself, or the
    /// thread a subagent was spawned from, at any depth.
    owners: HashMap<String, String>,
    /// Each subagent's parent, as far as known, held or not.
    parents: HashMap<String, String>,
    /// Traffic for threads nobody holds yet, in order.
    unclaimed: HashMap<String, Unclaimed>,
    /// The turn each routed thread runs.
    turns: HashMap<String, NativeTurn>,
    /// Threads that are conversations' own, held or not: started without a
    /// parent, or forked. Never taken for a subagent.
    roots: HashSet<String>,
    /// Launches that will claim a thread they are opening.
    launching: usize,
    /// The latest warnings that named no thread. A process used to send its
    /// own client these as it started -- a configuration it could not read,
    /// something deprecated -- so a conversation that starts later on the
    /// shared one hears them too.
    warnings: VecDeque<RpcInbound>,
}

/// Thread-less warnings kept for conversations that start later, at most.
const WARNINGS_KEPT: usize = 8;

/// Whether a message naming no thread is a warning for whoever starts next.
fn kept_for_later(inbound: &RpcInbound) -> bool {
    matches!(inbound, RpcInbound::Notification(notification)
    if matches!(
        notification.method.as_str(),
        "configWarning"
            | "deprecationNotice"
            | "warning"
            // Grok sends this during setup, before any conversation has
            // claimed the process. A thread-less notice would otherwise
            // be dropped.
            | "_x.ai/announcements/update"
    ))
}

struct Unclaimed {
    since: Instant,
    messages: VecDeque<RpcInbound>,
    asked: bool,
}

impl Router {
    fn routes(&self) -> std::sync::MutexGuard<'_, Routes> {
        self.routes
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn expect(&self) {
        self.routes().launching += 1;
    }

    fn unexpect(&self) {
        let mut routes = self.routes();
        routes.launching = routes.launching.saturating_sub(1);
    }

    fn root(&self, thread: &str) {
        self.routes().roots.insert(thread.to_owned());
    }

    fn claim(&self, thread: &str) -> Result<Inbox, String> {
        let mut routes = self.routes();
        if routes.owners.contains_key(thread) {
            return Err("This Codex thread is already open in another conversation".to_owned());
        }
        routes.roots.insert(thread.to_owned());
        routes.parents.remove(thread);
        let (sender, inbox) = mpsc::unbounded_channel();
        for warning in &routes.warnings {
            let _ = sender.send(warning.clone());
        }
        routes.inboxes.insert(thread.to_owned(), sender);
        routes.owners.insert(thread.to_owned(), thread.to_owned());
        routes.settle(thread);
        Ok(inbox)
    }

    fn unclaim(&self, thread: &str) {
        let mut routes = self.routes();
        routes.inboxes.remove(thread);
        let family: Vec<String> = routes
            .owners
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(member, _)| member.clone())
            .collect();
        for member in family {
            routes.owners.remove(&member);
            routes.turns.remove(&member);
        }
    }

    fn family(&self, thread: &str) -> Vec<(String, Option<String>)> {
        let routes = self.routes();
        let mut family: Vec<(String, Option<String>)> = routes
            .owners
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(member, _)| {
                (
                    member.clone(),
                    routes.turns.get(member).map(|turn| turn.id.clone()),
                )
            })
            .collect();
        // The conversation's own thread first, then its subagents.
        family.sort_by_key(|(member, _)| member != thread);
        family
    }

    fn turn_root(&self, thread: &str, turn: &str) -> Option<String> {
        self.routes()
            .turns
            .get(thread)
            .filter(|active| active.id == turn)
            .and_then(|active| active.root.clone())
    }

    /// `thread` is a subagent of `parent`.
    fn adopt(&self, thread: &str, parent: &str) {
        let mut routes = self.routes();
        routes.parents.insert(thread.to_owned(), parent.to_owned());
        routes.settle(parent);
    }

    fn close_all(&self) {
        let mut routes = self.routes();
        routes.inboxes.clear();
        routes.owners.clear();
        routes.unclaimed.clear();
        routes.turns.clear();
        routes.warnings.clear();
    }

    /// Callbacks that waited too long for a conversation, to be refused.
    fn expire(&self, now: Instant) -> Vec<synchord_protocol::RpcRequest> {
        let mut routes = self.routes();
        let expired: Vec<String> = routes
            .unclaimed
            .iter()
            .filter(|(_, waiting)| now.duration_since(waiting.since) > UNCLAIMED_WAIT)
            .map(|(thread, _)| thread.clone())
            .collect();
        let mut requests = Vec::new();
        for thread in expired {
            if let Some(waiting) = routes.unclaimed.remove(&thread) {
                requests.extend(
                    waiting
                        .messages
                        .into_iter()
                        .filter_map(|message| match message {
                            RpcInbound::Request(request) => Some(request),
                            _ => None,
                        }),
                );
            }
        }
        requests
    }

    fn deliver(&self, inbound: RpcInbound, now: Instant) -> Delivery {
        let mut guard = self.routes();
        let routes = &mut *guard;
        let thread = match &inbound {
            RpcInbound::Notification(notification) => {
                if notification.method == "thread/started" {
                    let started = &notification.params["thread"];
                    let id = started.get("id").and_then(Value::as_str);
                    match (id, started.get("parentThreadId").and_then(Value::as_str)) {
                        (Some(id), Some(parent)) => {
                            routes.parents.insert(id.to_owned(), parent.to_owned());
                            routes.settle(parent);
                        }
                        (Some(id), None) => {
                            routes.roots.insert(id.to_owned());
                        }
                        _ => {}
                    }
                    id.map(str::to_owned)
                } else {
                    thread_of(&notification.params)
                }
            }
            RpcInbound::Request(request)
                if request.method == "_x.ai/mcp/elicit"
                    || request.method == "_x.ai/mcp/elicit_complete" =>
            {
                mcp_elicit_thread(&request.params)
            }
            RpcInbound::Request(request) => thread_of(&request.params),
            RpcInbound::ProtocolError(_) => None,
        };
        // One conversation, and the card names no session: it is that
        // conversation's. Two conversations and nobody signing in leave it
        // unanswered, so the address is not shown on the wrong one.
        let thread = thread.or_else(|| {
            let RpcInbound::Request(request) = &inbound else {
                return None;
            };
            (request.method == "_x.ai/mcp/elicit" && routes.inboxes.len() == 1)
                .then(|| routes.inboxes.keys().next().cloned())
                .flatten()
        });
        let Some(thread) = thread else {
            if let RpcInbound::Request(request) = inbound {
                return Delivery::Unanswerable(request);
            }
            // What names no thread goes to every conversation, as each
            // process used to send it to its own.
            for inbox in routes.inboxes.values() {
                let _ = inbox.send(inbound.clone());
            }
            if kept_for_later(&inbound) {
                routes.warnings.push_back(inbound);
                if routes.warnings.len() > WARNINGS_KEPT {
                    routes.warnings.pop_front();
                }
            }
            return Delivery::Done;
        };
        if let RpcInbound::Notification(notification) = &inbound {
            match notification.method.as_str() {
                // A parent names the subagents it spawns before they speak.
                "item/started" | "item/completed" if routes.owners.contains_key(&thread) => {
                    for child in spawned(&notification.params["item"]) {
                        if child != thread
                            && !routes.owners.contains_key(&child)
                            && !routes.roots.contains(&child)
                        {
                            routes.parents.insert(child, thread.clone());
                        }
                    }
                    routes.settle(&thread);
                }
                "turn/started" => {
                    if let Some(turn) = notification
                        .params
                        .pointer("/turn/id")
                        .and_then(Value::as_str)
                    {
                        routes.turns.insert(
                            thread.clone(),
                            NativeTurn {
                                id: turn.to_owned(),
                                root: notification
                                    .params
                                    .pointer("/turn/rootTurnId")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            },
                        );
                    }
                }
                "turn/completed"
                    if notification
                        .params
                        .pointer("/turn/id")
                        .and_then(Value::as_str)
                        .is_none_or(|id| {
                            routes.turns.get(&thread).is_some_and(|turn| turn.id == id)
                        }) =>
                {
                    routes.turns.remove(&thread);
                }
                _ => {}
            }
        }
        // With one conversation on the process and none starting, a thread
        // nobody named can only be one of its subagents, as each process's
        // other threads were before.
        if !routes.owners.contains_key(&thread)
            && !routes.roots.contains(&thread)
            && !routes.parents.contains_key(&thread)
            && routes.launching == 0
            && routes.inboxes.len() == 1
            && let Some(only) = routes.inboxes.keys().next().cloned()
        {
            routes.parents.insert(thread.clone(), only.clone());
            routes.settle(&only);
        }
        if let Some(inbox) = routes
            .owners
            .get(&thread)
            .and_then(|owner| routes.inboxes.get(owner))
        {
            let _ = inbox.send(inbound);
            return Delivery::Done;
        }
        if routes.unclaimed.len() >= UNCLAIMED_THREADS && !routes.unclaimed.contains_key(&thread) {
            let oldest = routes
                .unclaimed
                .iter()
                .min_by_key(|(_, waiting)| waiting.since)
                .map(|(thread, _)| thread.clone());
            if let Some(oldest) = oldest {
                routes.unclaimed.remove(&oldest);
            }
        }
        // Known roots and children wait for their owner's claim. In particular,
        // a deleted root's notification must not trigger a read of its history.
        let parent_known = routes.parents.contains_key(&thread);
        let root_known = routes.roots.contains(&thread);
        let waiting = routes
            .unclaimed
            .entry(thread.clone())
            .or_insert_with(|| Unclaimed {
                since: now,
                messages: VecDeque::new(),
                asked: false,
            });
        if waiting.messages.len() == UNCLAIMED_MESSAGES {
            waiting.messages.pop_front();
        }
        waiting.messages.push_back(inbound);
        let ask = !waiting.asked && !parent_known && !root_known;
        waiting.asked = true;
        if ask {
            Delivery::Find(thread)
        } else {
            Delivery::Done
        }
    }
}

impl Routes {
    /// Give `thread`'s owner every subagent of it that is now known, and
    /// deliver what they had waiting.
    fn settle(&mut self, thread: &str) {
        let Some(owner) = self.owners.get(thread).cloned() else {
            return;
        };
        let mut adopted = vec![thread.to_owned()];
        while let Some(parent) = adopted.pop() {
            let children: Vec<String> = self
                .parents
                .iter()
                .filter(|(child, of)| {
                    of.as_str() == parent && !self.owners.contains_key(child.as_str())
                })
                .map(|(child, _)| child.clone())
                .collect();
            for child in children {
                self.owners.insert(child.clone(), owner.clone());
                adopted.push(child);
            }
            if let Some(waiting) = self.unclaimed.remove(&parent)
                && let Some(inbox) = self.inboxes.get(&owner)
            {
                for message in waiting.messages {
                    let _ = inbox.send(message);
                }
            }
        }
    }
}

/// The threads a parent's item says it spawned or talks to: a collaboration
/// call's receivers and the agents it reports on, or a subagent's activity.
fn spawned(item: &Value) -> Vec<String> {
    let mut threads: Vec<String> = item
        .get("receiverThreadIds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if let Some(states) = item.get("agentsStates").and_then(Value::as_object) {
        threads.extend(states.keys().cloned());
    }
    if let Some(agent) = item.get("agentThreadId").and_then(Value::as_str) {
        threads.push(agent.to_owned());
    }
    threads
}

/// The thread or session a message names: Codex's `threadId` (its v1
/// callbacks' `conversationId`), ACP's `sessionId`.
fn thread_of(params: &Value) -> Option<String> {
    params
        .get("threadId")
        .or_else(|| params.get("conversationId"))
        .or_else(|| params.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Where an MCP sign-in card goes. Grok's trigger uses `session_id`. A card
/// that names no session goes to the conversation that started the sign-in.
fn mcp_elicit_thread(params: &Value) -> Option<String> {
    thread_of(params)
        .or_else(|| {
            params
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or_else(|| {
            crate::grok_mcp_auth::server_name(params).and_then(crate::grok_mcp_auth::session_for)
        })
}

#[cfg(test)]
mod tests {
    use synchord_protocol::{RpcId, RpcNotification, RpcRequest};

    use super::*;

    fn note(method: &str, params: Value) -> RpcInbound {
        RpcInbound::Notification(RpcNotification::new(method, params))
    }

    fn ask(id: i32, method: &str, params: Value) -> RpcInbound {
        RpcInbound::Request(RpcRequest::new(RpcId::Number(id), method, params))
    }

    fn text(inbound: &RpcInbound) -> String {
        match inbound {
            RpcInbound::Notification(note) => format!("{} {}", note.method, note.params),
            RpcInbound::Request(request) => format!("ask {} {}", request.method, request.params),
            RpcInbound::ProtocolError(error) => format!("error {error}"),
        }
    }

    fn drain(inbox: &mut Inbox) -> Vec<String> {
        let mut received = Vec::new();
        while let Ok(inbound) = inbox.try_recv() {
            received.push(text(&inbound));
        }
        received
    }

    fn delta(thread: &str, word: &str) -> RpcInbound {
        note(
            "item/agentMessage/delta",
            json!({"threadId": thread, "delta": word}),
        )
    }

    /// Two conversations on one process each get their own thread's traffic.
    #[test]
    fn each_conversation_gets_its_own_threads_traffic() {
        let router = Router::default();
        let now = Instant::now();
        let mut first = router.claim("a").unwrap();
        let mut second = router.claim("b").unwrap();
        router.deliver(delta("a", "one"), now);
        router.deliver(delta("b", "two"), now);
        router.deliver(
            ask(
                7,
                "item/commandExecution/requestApproval",
                json!({"threadId": "b"}),
            ),
            now,
        );
        assert_eq!(drain(&mut first), [text(&delta("a", "one"))]);
        let second = drain(&mut second);
        assert_eq!(second.len(), 2, "{second:?}");
        assert!(second[1].starts_with("ask item/commandExecution/requestApproval"));
        assert!(router.claim("a").is_err(), "one conversation per thread");
    }

    /// What a thread sends before its conversation holds it -- a resumed
    /// goal begins at once -- is delivered first, in order, once it does.
    #[test]
    fn traffic_before_the_claim_comes_first_in_order() {
        let router = Router::default();
        let now = Instant::now();
        assert!(
            matches!(router.deliver(delta("a", "one"), now), Delivery::Find(thread) if thread == "a")
        );
        assert!(
            matches!(router.deliver(delta("a", "two"), now), Delivery::Done),
            "asked once"
        );
        let mut inbox = router.claim("a").unwrap();
        router.deliver(delta("a", "three"), now);
        assert_eq!(
            drain(&mut inbox),
            [delta("a", "one"), delta("a", "two"), delta("a", "three")]
                .iter()
                .map(text)
                .collect::<Vec<_>>()
        );
    }

    /// A subagent's traffic goes to the conversation that spawned it, at any
    /// depth, whether it names its parent before or after it speaks.
    #[test]
    fn a_subagent_belongs_to_the_conversation_it_was_spawned_from() {
        let router = Router::default();
        let now = Instant::now();
        let mut parent = router.claim("root").unwrap();
        let mut other = router.claim("other").unwrap();
        router.deliver(
            note(
                "thread/started",
                json!({"thread": {"id": "child", "parentThreadId": "root"}}),
            ),
            now,
        );
        router.deliver(delta("child", "from child"), now);
        // A grandchild speaks before its start is seen, then Codex names it.
        router.deliver(delta("grandchild", "early"), now);
        router.adopt("grandchild", "child");
        router.deliver(
            ask(
                3,
                "item/fileChange/requestApproval",
                json!({"threadId": "grandchild"}),
            ),
            now,
        );
        let received = drain(&mut parent);
        assert_eq!(received.len(), 4, "{received:?}");
        assert!(received[1].contains("from child"));
        assert!(received[2].contains("early"));
        assert!(received[3].starts_with("ask item/fileChange/requestApproval"));
        assert!(drain(&mut other).is_empty());
        let family: Vec<String> = router
            .family("root")
            .into_iter()
            .map(|(thread, _)| thread)
            .collect();
        assert_eq!(family[0], "root", "its own thread first");
        assert_eq!(family.len(), 3);
    }

    /// Grok names a child session on the parent, then that session speaks
    /// with its own `sessionId`. With two conversations, the update waits
    /// until the spawn adopts it, and the other conversation never sees it.
    #[test]
    fn an_acp_child_session_follows_the_conversation_that_adopted_it() {
        let router = Router::default();
        let now = Instant::now();
        let mut parent = router.claim("root").unwrap();
        let mut other = router.claim("other").unwrap();
        let update = note(
            "session/update",
            json!({
                "sessionId": "child",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "from child"}
                }
            }),
        );
        router.deliver(update.clone(), now);
        assert!(drain(&mut parent).is_empty());
        assert!(drain(&mut other).is_empty());
        router.adopt("child", "root");
        let received = drain(&mut parent);
        assert_eq!(received, [text(&update)]);
        assert!(drain(&mut other).is_empty());
    }

    /// What names no thread goes to every conversation, as each process sent
    /// it to its own; a callback naming none has nobody to answer it.
    #[test]
    fn what_names_no_thread_goes_to_every_conversation() {
        let router = Router::default();
        let now = Instant::now();
        let mut first = router.claim("a").unwrap();
        let mut second = router.claim("b").unwrap();
        router.deliver(note("skills/changed", json!({})), now);
        assert_eq!(drain(&mut first).len(), 1);
        assert_eq!(drain(&mut second).len(), 1);
        assert!(matches!(
            router.deliver(ask(9, "account/chatgptAuthTokens/refresh", json!({})), now),
            Delivery::Unanswerable(request) if request.id == RpcId::Number(9)
        ));
    }

    /// 1.0.52: `_x.ai/hooks/run` with no session still has to deny. An error
    /// is the fail-open. `stop` is not a tool gate.
    #[test]
    fn a_client_hook_with_no_session_is_denied() {
        let deny = grok_client_hook_result(
            "_x.ai/hooks/run",
            &json!({"hookEventName": "pre_tool_use", "toolName": "run_terminal_command"}),
        )
        .expect("hook method");
        assert_eq!(deny["decision"], "deny");
        assert!(deny["reason"].as_str().unwrap().contains("client hook"));
        assert_eq!(
            grok_client_hook_result("x.ai/hooks/run", &json!({})).expect("alias")["decision"],
            "deny"
        );
        assert!(
            grok_client_hook_result("_x.ai/hooks/run", &json!({"hookEventName": "stop"}))
                .expect("stop")
                .get("decision")
                .is_none()
        );
        assert!(grok_client_hook_result("session/request_permission", &json!({})).is_none());
    }

    #[test]
    fn an_old_completion_cannot_end_a_new_child_turn_or_replace_its_root() {
        let router = Router::default();
        let now = Instant::now();
        let _inbox = router.claim("root").unwrap();
        router.deliver(
            note(
                "thread/started",
                json!({"thread":{"id":"child","parentThreadId":"root"}}),
            ),
            now,
        );
        router.deliver(
            note(
                "turn/started",
                json!({"threadId":"child","turn":{"id":"new","rootTurnId":"original-root-turn"}}),
            ),
            now,
        );
        router.deliver(
            note(
                "turn/completed",
                json!({"threadId":"child","turn":{"id":"old"}}),
            ),
            now,
        );
        assert_eq!(
            router.turn_root("child", "new").as_deref(),
            Some("original-root-turn")
        );
        assert!(router.turn_root("child", "old").is_none());
        assert_eq!(
            router.family("root")[1],
            ("child".to_owned(), Some("new".to_owned()))
        );
        router.deliver(
            note(
                "turn/completed",
                json!({"threadId":"child","turn":{"id":"new"}}),
            ),
            now,
        );
        assert!(router.turn_root("child", "new").is_none());
    }

    /// A warning naming no thread -- a configuration the process could not
    /// read -- reaches a conversation that starts later too, and the last few
    /// only; other thread-less traffic does not wait.
    #[test]
    fn a_warning_naming_no_thread_waits_for_later_conversations() {
        let router = Router::default();
        let now = Instant::now();
        router.deliver(note("configWarning", json!({"summary": "bad key"})), now);
        router.deliver(note("skills/changed", json!({})), now);
        for n in 0..WARNINGS_KEPT {
            router.deliver(note("warning", json!({"message": n})), now);
        }
        let mut later = router.claim("later").unwrap();
        let heard = drain(&mut later);
        assert_eq!(heard.len(), WARNINGS_KEPT);
        assert!(
            heard.iter().all(|said| said.starts_with("warning ")),
            "{heard:?}"
        );
        router.close_all();
        let mut after = router.claim("after").unwrap();
        assert!(drain(&mut after).is_empty());
    }

    /// A sign-in card with no session reaches the conversation that asked
    /// to sign in, and not the other conversation on the process.
    #[test]
    fn an_mcp_elicit_reaches_the_conversation_signing_in() {
        let router = Router::default();
        let now = Instant::now();
        let mut signing_in = router.claim("native-1").unwrap();
        let mut other = router.claim("native-2").unwrap();
        let wait = crate::grok_mcp_auth::begin("route-probe", "native-1");
        assert!(matches!(
            router.deliver(
                ask(
                    4,
                    "_x.ai/mcp/elicit",
                    json!({"serverName":"route-probe","mode":"url","url":"http://127.0.0.1:9/a"}),
                ),
                now,
            ),
            Delivery::Done
        ));
        let got = drain(&mut signing_in);
        assert!(
            got.iter().any(|line| line.contains("_x.ai/mcp/elicit")),
            "{got:?}"
        );
        assert!(drain(&mut other).is_empty());
        crate::grok_mcp_auth::cancel("route-probe");
        drop(wait);
    }

    /// One open conversation is asked a card that names no session.
    #[test]
    fn one_conversation_is_shown_an_unnamed_mcp_elicit() {
        let router = Router::default();
        let now = Instant::now();
        let mut only = router.claim("only").unwrap();
        router.deliver(
            ask(
                5,
                "_x.ai/mcp/elicit",
                json!({"serverName":"probe","mode":"url","url":"https://auth.example/a"}),
            ),
            now,
        );
        assert!(
            drain(&mut only)
                .iter()
                .any(|line| line.contains("https://auth.example/a"))
        );
    }

    /// `session_id` is the name the trigger uses, and it routes the card.
    #[test]
    fn an_mcp_elicit_session_id_reaches_that_conversation() {
        let router = Router::default();
        let now = Instant::now();
        let mut first = router.claim("native-1").unwrap();
        let mut second = router.claim("native-2").unwrap();
        router.deliver(
            ask(
                6,
                "_x.ai/mcp/elicit",
                json!({"session_id":"native-2","serverName":"probe","url":"https://auth.example/b"}),
            ),
            now,
        );
        assert!(drain(&mut first).is_empty());
        assert!(!drain(&mut second).is_empty());
    }

    /// Grok's setup announcement names no session and arrives before
    /// `session/new` is claimed. It still reaches that conversation.
    #[test]
    fn an_announcement_with_no_session_waits_for_the_conversation() {
        let router = Router::default();
        let now = Instant::now();
        router.deliver(
            note(
                "_x.ai/announcements/update",
                json!({"announcements":[{"id":"kept"}]}),
            ),
            now,
        );
        let mut later = router.claim("later").unwrap();
        let heard = drain(&mut later);
        assert_eq!(heard.len(), 1, "{heard:?}");
        assert!(
            heard[0].starts_with("_x.ai/announcements/update"),
            "{heard:?}"
        );
    }

    /// Closing a conversation ends its inbox and its subagents' routes; the
    /// turns each runs are known until then, for stopping them.
    #[test]
    fn a_closed_conversation_takes_its_subagents_with_it() {
        let router = Router::default();
        let now = Instant::now();
        let mut inbox = router.claim("root").unwrap();
        router.deliver(
            note(
                "thread/started",
                json!({"thread": {"id": "child", "parentThreadId": "root"}}),
            ),
            now,
        );
        router.deliver(
            note(
                "turn/started",
                json!({"threadId": "root", "turn": {"id": "t1"}}),
            ),
            now,
        );
        router.deliver(
            note(
                "turn/started",
                json!({"threadId": "child", "turn": {"id": "t2"}}),
            ),
            now,
        );
        router.deliver(
            note(
                "turn/completed",
                json!({"threadId": "root", "turn": {"id": "t1"}}),
            ),
            now,
        );
        let family = router.family("root");
        assert_eq!(
            family,
            [
                ("root".to_owned(), None),
                ("child".to_owned(), Some("t2".to_owned()))
            ]
        );
        drain(&mut inbox);
        router.unclaim("root");
        assert!(router.family("root").is_empty());
        assert!(matches!(
            inbox.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
        // Late traffic for either waits for a claim, as any unheld thread's.
        assert!(matches!(
            router.deliver(delta("child", "late"), now),
            Delivery::Done
        ));
        assert!(router.claim("root").is_ok(), "held again once reopened");
    }

    /// A callback nobody claims is refused after a while rather than left
    /// waiting forever.
    #[test]
    fn an_unclaimed_callback_is_refused_after_a_while() {
        let router = Router::default();
        let start = Instant::now();
        router.deliver(
            ask(5, "item/tool/requestUserInput", json!({"threadId": "gone"})),
            start,
        );
        router.deliver(delta("gone", "late"), start);
        assert!(router.expire(start + Duration::from_secs(1)).is_empty());
        let refused = router.expire(start + UNCLAIMED_WAIT + Duration::from_secs(1));
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].id, RpcId::Number(5));
        let mut inbox = router.claim("gone").unwrap();
        assert!(drain(&mut inbox).is_empty(), "nothing left once expired");
    }

    /// A parent names the subagents it spawns in its own items, before they
    /// speak, so they reach it even with other conversations on the process.
    #[test]
    fn a_parent_names_its_subagents_in_its_items() {
        let router = Router::default();
        let now = Instant::now();
        let mut parent = router.claim("root").unwrap();
        let mut other = router.claim("other").unwrap();
        let spawn = json!({"threadId": "root", "item": {"type": "collabAgentToolCall",
            "receiverThreadIds": ["v1-child"], "agentsStates": {"v1-other": {"status": "pendingInit"}}}});
        router.deliver(note("item/started", spawn), now);
        router.deliver(note("item/completed", json!({"threadId": "root", "item": {"type": "subAgentActivity", "agentThreadId": "v2-child"}})), now);
        for child in ["v1-child", "v1-other", "v2-child"] {
            router.deliver(delta(child, child), now);
        }
        assert_eq!(drain(&mut parent).len(), 5);
        assert!(drain(&mut other).is_empty());
    }

    /// With one conversation on the process, a thread nobody named is its
    /// subagent, as each process's other threads were before -- but not
    /// while another conversation is starting, and never a thread that is a
    /// conversation's own.
    #[test]
    fn the_one_conversation_takes_what_can_only_be_its() {
        let router = Router::default();
        let now = Instant::now();
        let mut only = router.claim("root").unwrap();
        router.deliver(delta("unnamed", "mine"), now);
        assert_eq!(drain(&mut only).len(), 1);

        // Another conversation starting: its new thread is not taken.
        router.expect();
        assert!(matches!(
            router.deliver(delta("new", "starting"), now),
            Delivery::Find(_)
        ));
        assert!(drain(&mut only).is_empty());
        let mut second = router.claim("new").unwrap();
        router.unexpect();
        assert_eq!(drain(&mut second).len(), 1, "it gets its own traffic");

        // A fork, or a thread started without a parent, is nobody's subagent.
        router.unclaim("new");
        router.root("fork");
        router.deliver(
            note(
                "thread/started",
                json!({"thread": {"id": "started", "parentThreadId": null}}),
            ),
            now,
        );
        assert!(matches!(
            router.deliver(delta("fork", "fork's"), now),
            Delivery::Done
        ));
        assert!(matches!(
            router.deliver(delta("started", "its own"), now),
            Delivery::Done
        ));
        assert!(drain(&mut only).is_empty());
    }

    /// When the process ends, every conversation's inbox ends.
    #[test]
    fn a_process_that_ended_routes_nothing_more() {
        let router = Router::default();
        let mut first = router.claim("a").unwrap();
        router.close_all();
        assert!(matches!(
            first.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
        assert!(router.family("a").is_empty());
    }
}
