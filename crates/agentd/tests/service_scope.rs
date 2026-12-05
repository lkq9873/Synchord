//! Two real service processes, account-free native stand-ins and actual state.
//! Explicit source mismatches must fail before resource lookup or mutation,
//! including live terminals and shutdown; reconnect preserves durable IDs.
use serde_json::{Value, json};
use std::{path::Path, process::Stdio, time::Duration};
use synchord_protocol::SERVICE_SCOPE_MISMATCH;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

struct Service {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    seq: i32,
    scope: Value,
    scoped: bool,
    frames: Vec<Value>,
}

impl Service {
    fn spawn(root: &Path) -> Self {
        let home = root.join("home");
        for dir in [
            &home,
            &home.join("Roaming"),
            &home.join("Local"),
            &root.join("workspace"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command.env_clear();
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", system_root);
        }
        let fixture = env!("CARGO_BIN_EXE_agentd-native-fixture");
        command
            .arg("--stdio")
            .current_dir(root)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("Roaming"))
            .env("LOCALAPPDATA", home.join("Local"))
            .env("CODEX_HOME", home.join(".codex"))
            .env("SYNCHORD_STATE_DIR", root.join("state"))
            .env("SYNCHORD_CODEX_PATH", fixture)
            .env("SYNCHORD_SHELL_PATH", fixture)
            .env("SYNCHORD_FIXTURE_MODE", "codex");
        for agent in ["GROK", "MUSE", "CLAUDE", "ANTIGRAVITY_SERVER"] {
            command.env(format!("SYNCHORD_{agent}_PATH"), root.join("missing.exe"));
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            seq: 0,
            scope: Value::Null,
            scoped: false,
            frames: Vec::new(),
        }
    }

    async fn start(root: &Path, scoped: bool) -> Self {
        Self::start_expected(root, scoped, Value::Null).await
    }

    async fn start_expected(root: &Path, scoped: bool, expected: Value) -> Self {
        let mut service = Self::spawn(root);
        let result = service
            .call_in(
                "agentd.initialize",
                json!({"requireServiceScope":scoped,"expectedServiceId":expected}),
                Value::Null,
            )
            .await;
        assert_eq!(result["capabilities"]["serviceScopeV1"], true);
        service.scope = result["service"]["scope"].clone();
        assert!(service.scope["serviceId"].is_string());
        service.scoped = scoped;
        service
    }

    async fn send(&mut self, frame: &Value) {
        timeout(
            Duration::from_secs(10),
            self.input
                .as_mut()
                .unwrap()
                .write_all(format!("{frame}\n").as_bytes()),
        )
        .await
        .unwrap()
        .unwrap();
    }

    async fn read(&mut self) -> Value {
        let mut line = String::new();
        let size = timeout(Duration::from_secs(15), self.output.read_line(&mut line))
            .await
            .expect("service response deadline")
            .unwrap();
        assert!(size > 0, "service exited before responding");
        serde_json::from_str(&line).unwrap()
    }

    async fn response(&mut self, id: i32) -> Value {
        loop {
            let frame = self.read().await;
            if frame["method"].is_null() && frame["id"] == id {
                return frame;
            }
            self.frames.push(frame);
        }
    }

    async fn raw(&mut self, method: &str, params: Value, scope: Value) -> Value {
        self.seq += 1;
        let mut request = json!({"jsonrpc":"2.0","id":self.seq,"method":method,"params":params});
        if !scope.is_null() {
            request["serviceScope"] = scope;
        }
        self.send(&request).await;
        self.response(self.seq).await
    }

    async fn call_in(&mut self, method: &str, params: Value, scope: Value) -> Value {
        let response = self.raw(method, params, scope).await;
        assert!(response["error"].is_null(), "{method}: {response}");
        if !self.scope.is_null() {
            assert_eq!(response["serviceScope"], self.scope);
        }
        response["result"].clone()
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        let scope = if self.scoped {
            self.scope.clone()
        } else {
            Value::Null
        };
        self.call_in(method, params, scope).await
    }

    async fn rejected(&mut self, method: &str, params: Value, scope: Value) {
        let frame = self.raw(method, params, scope).await;
        assert_eq!(
            frame["error"]["code"], SERVICE_SCOPE_MISMATCH,
            "{method}: {frame}"
        );
        assert_eq!(frame["serviceScope"], self.scope);
    }

    async fn session(&mut self, root: &Path) -> Value {
        self.call("session.create", json!({"agent":"codex","transport":"native","workspacePath":root.join("workspace"),"model":"gpt-fixture","reasoningEffort":"low"})).await["snapshot"]["sessionId"].clone()
    }

    async fn terminal(&mut self, session: &Value) -> Value {
        self.call("terminal.open", json!({"owner":{"type":"session","session_id":session},"cols":80,"rows":24,"profile":"default_shell"})).await["terminalId"].clone()
    }

    async fn disconnected(mut self) {
        drop(self.input.take());
        assert!(
            timeout(Duration::from_secs(20), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }

    async fn stop(mut self) {
        self.call("agentd.shutdown", json!({})).await;
        assert!(
            timeout(Duration::from_secs(15), self.child.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

fn native(root: &Path, session: &Value) -> Value {
    let state: Value =
        serde_json::from_slice(&std::fs::read(root.join("state/state.json")).unwrap()).unwrap();
    state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"] == *session)
        .unwrap()["nativeSessionId"]
        .clone()
}

#[tokio::test]
async fn foreign_and_missing_scopes_cannot_touch_sessions_projects_terminals_worktrees_or_shutdown()
{
    let a_root = tempfile::tempdir().unwrap();
    let b_root = tempfile::tempdir().unwrap();
    let a = Service::start(a_root.path(), true).await;
    let mut b = Service::start(b_root.path(), true).await;
    assert_ne!(a.scope["serviceId"], b.scope["serviceId"]);
    let session = b.session(b_root.path()).await;
    let terminal = b.terminal(&session).await;
    let before = native(b_root.path(), &session);
    for (method, params) in [
        ("session.delete", json!({"sessionId":session})),
        ("session.open", json!({"sessionId":session})),
        (
            "turn.start",
            json!({"sessionId":session,"prompt":"stale phone action"}),
        ),
        (
            "project.remove",
            json!({"workspacePath":b_root.path().join("workspace")}),
        ),
        ("terminal.close", json!({"terminalId":terminal})),
        (
            "terminal.write",
            json!({"terminalId":terminal,"data":"cXVpdAo="}),
        ),
        ("git.worktree.create", json!({})),
        ("git.worktree.remove", json!({})),
        ("nativeHistory.list", json!({"agent":"codex"})),
        ("agentd.shutdown", json!({})),
    ] {
        b.rejected(method, params.clone(), a.scope.clone()).await;
        b.rejected(method, params, Value::Null).await;
    }
    assert_eq!(
        b.call("session.snapshot", json!({"sessionId":session}))
            .await["sessionId"],
        session
    );
    assert_eq!(native(b_root.path(), &session), before);
    assert_eq!(
        b.call("terminal.close", json!({"terminalId":terminal}))
            .await["closed"],
        true
    );
    a.stop().await;
    b.stop().await;
}

#[tokio::test]
async fn disconnect_and_restart_preserve_project_session_and_native_ids_but_expire_live_actions() {
    let root = tempfile::tempdir().unwrap();
    let mut service = Service::start(root.path(), true).await;
    let session = service.session(root.path()).await;
    let before = native(root.path(), &session);
    let old_scope = service.scope.clone();
    let project = service
        .call(
            "project.add",
            json!({"workspacePath":root.path().join("workspace")}),
        )
        .await["project"]
        .clone();
    let _terminal = service.terminal(&session).await;
    service.disconnected().await;
    let mut next = Service::start_expected(root.path(), true, old_scope["serviceId"].clone()).await;
    assert_eq!(old_scope["serviceId"], next.scope["serviceId"]);
    assert_ne!(old_scope["instanceId"], next.scope["instanceId"]);
    let after = next
        .call(
            "project.add",
            json!({"workspacePath":root.path().join("workspace")}),
        )
        .await["project"]
        .clone();
    assert_eq!(project["workspaceRoot"], after["workspaceRoot"]);
    assert_eq!(project["environment"], after["environment"]);
    let opened = next
        .call("session.open", json!({"sessionId":session}))
        .await;
    assert_eq!(opened["snapshot"]["sessionId"], session);
    assert_eq!(opened["nativeResumed"], true);
    assert_eq!(native(root.path(), &session), before);
    let terminal = next.terminal(&session).await;
    next.rejected(
        "terminal.close",
        json!({"terminalId":terminal}),
        old_scope.clone(),
    )
    .await;
    next.rejected(
        "turn.start",
        json!({"sessionId":session,"prompt":"queued phone request from before restart"}),
        old_scope,
    )
    .await;
    assert_eq!(
        next.call("terminal.close", json!({"terminalId":terminal}))
            .await["closed"],
        true
    );
    next.stop().await;
}

#[tokio::test]
async fn pipelined_unscoped_work_cannot_overtake_scoped_initialization() {
    let root = tempfile::tempdir().unwrap();
    let mut service = Service::spawn(root.path());
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"agentd.initialize","params":{"requireServiceScope":true}});
    let sneaked = json!({"jsonrpc":"2.0","id":2,"method":"project.add","params":{"workspacePath":root.path().join("workspace")}});
    service
        .input
        .as_mut()
        .unwrap()
        .write_all(format!("{initialize}\n{sneaked}\n").as_bytes())
        .await
        .unwrap();
    let mut results = Vec::new();
    while results.len() < 2 {
        let frame = service.read().await;
        if frame["method"].is_null() {
            results.push(frame);
        }
    }
    let initialized = results.iter().find(|r| r["id"] == 1).unwrap();
    service.scope = initialized["result"]["service"]["scope"].clone();
    service.scoped = true;
    service.seq = 2;
    assert!(service.scope["serviceId"].is_string());
    assert_eq!(
        results.iter().find(|r| r["id"] == 2).unwrap()["error"]["code"],
        SERVICE_SCOPE_MISMATCH
    );
    let state: Value =
        serde_json::from_slice(&std::fs::read(root.path().join("state/state.json")).unwrap())
            .unwrap();
    assert_eq!(state["projects"].as_array().unwrap().len(), 0);
    service
        .call("agentd.initialize", json!({"requireServiceScope":false}))
        .await;
    service
        .rejected(
            "project.add",
            json!({"workspacePath":root.path().join("workspace")}),
            Value::Null,
        )
        .await;
    service.stop().await;
}

#[tokio::test]
async fn legacy_clients_keep_working_but_explicit_owner_assertions_cannot_rebind_projects() {
    let a_root = tempfile::tempdir().unwrap();
    let b_root = tempfile::tempdir().unwrap();
    let mut a = Service::start(a_root.path(), false).await;
    let mut b = Service::start(b_root.path(), true).await;
    let b_project = b
        .call(
            "project.add",
            json!({"workspacePath":b_root.path().join("workspace")}),
        )
        .await["project"]
        .clone();
    let wrong = b_project["environment"].clone();
    let error = a
        .raw(
            "agentd.initialize",
            json!({"expectedServiceId":b.scope["serviceId"]}),
            Value::Null,
        )
        .await;
    assert_eq!(error["error"]["code"], SERVICE_SCOPE_MISMATCH);
    a.rejected(
        "project.add",
        json!({"workspacePath":a_root.path().join("workspace"),"environment":wrong}),
        Value::Null,
    )
    .await;
    let project = a
        .call(
            "project.add",
            json!({"workspacePath":a_root.path().join("workspace"),"name":"Original"}),
        )
        .await["project"]
        .clone();
    assert_eq!(project["environment"]["serviceId"], a.scope["serviceId"]);
    a.rejected("project.update", json!({"workspaceRoot":project["workspaceRoot"],"name":"Wrong owner","environment":b_project["environment"]}), Value::Null).await;
    let same = a
        .call(
            "project.add",
            json!({"workspacePath":a_root.path().join("workspace")}),
        )
        .await["project"]
        .clone();
    assert_eq!(same["name"], "Original");
    let index: Value =
        serde_json::from_slice(&std::fs::read(a_root.path().join("state/state.json")).unwrap())
            .unwrap();
    assert!(
        index["projects"][0].get("environment").is_none(),
        "old strict index must stay readable on rollback"
    );
    a.stop().await;
    b.stop().await;
}

#[tokio::test]
async fn a_corrupt_identity_refuses_start_before_the_saved_index_or_history_is_changed() {
    let root = tempfile::tempdir().unwrap();
    let mut service = Service::start(root.path(), true).await;
    let session = service.session(root.path()).await;
    service.stop().await;
    let state = root.path().join("state/state.json");
    let before = std::fs::read(&state).unwrap();
    let events = root.path().join("state/events");
    let histories: Vec<_> = std::fs::read_dir(&events)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            let b = std::fs::read(&p).unwrap();
            (p, b)
        })
        .collect();
    assert!(!histories.is_empty());
    std::fs::write(
        root.path().join("state/service-identity.json"),
        b"partial identity",
    )
    .unwrap();
    let mut broken = Service::spawn(root.path());
    assert!(
        !timeout(Duration::from_secs(10), broken.child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    assert_eq!(std::fs::read(state).unwrap(), before, "{session}");
    for (p, b) in histories {
        assert_eq!(std::fs::read(p).unwrap(), b);
    }
    assert_eq!(
        std::fs::read(root.path().join("state/service-identity.json")).unwrap(),
        b"partial identity"
    );
}

#[tokio::test]
async fn index_recovery_retains_the_original_service_namespace() {
    let root = tempfile::tempdir().unwrap();
    let service = Service::start(root.path(), true).await;
    let first = service.scope.clone();
    service.stop().await;
    std::fs::write(root.path().join("state/state.json"), b"broken index").unwrap();
    let next = Service::start_expected(root.path(), true, first["serviceId"].clone()).await;
    assert_eq!(first["serviceId"], next.scope["serviceId"]);
    assert_ne!(first["instanceId"], next.scope["instanceId"]);
    next.stop().await;
}

#[tokio::test]
async fn failed_scoped_handshakes_cannot_fall_back_to_executing_unscoped_work() {
    for params in [
        json!({"requireServiceScope":true,"expectedServiceId":"another-service"}),
        json!({"requireServiceScope":true,"nativeHistoryLocations":"invalid shape"}),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut service = Service::spawn(root.path());
        let initialize =
            json!({"jsonrpc":"2.0","id":1,"method":"agentd.initialize","params":params});
        let work = json!({"jsonrpc":"2.0","id":2,"method":"project.add","params":{"workspacePath":root.path().join("workspace")}});
        service
            .input
            .as_mut()
            .unwrap()
            .write_all(format!("{initialize}\n{work}\n").as_bytes())
            .await
            .unwrap();
        let mut frames = Vec::new();
        while frames.len() < 2 {
            frames.push(service.read().await);
        }
        let rejected = frames.iter().find(|f| f["id"] == 1).unwrap();
        assert!(rejected.get("error").is_some(), "{rejected}");
        service.scope = rejected["serviceScope"].clone();
        service.scoped = true;
        service.seq = 2;
        assert_eq!(
            frames.iter().find(|f| f["id"] == 2).unwrap()["error"]["code"],
            SERVICE_SCOPE_MISMATCH
        );
        let state: Value =
            serde_json::from_slice(&std::fs::read(root.path().join("state/state.json")).unwrap())
                .unwrap();
        assert_eq!(state["projects"].as_array().unwrap().len(), 0);
        service.stop().await;
    }
}
