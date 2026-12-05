//! Codex workspace trust admission with an isolated native protocol stand-in.
#![cfg(unix)]

use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcTransportError, connect_rpc};
use tokio::{process::Command, time::timeout};

const TRUST_METHODS: &str = r#"
    elif method == 'config/read':
        project = root / 'ws'
        if (root / 'untrusted').exists():
            reason = f'{project} is marked as untrusted in the effective configuration.'
        else:
            reason = f'To load project-local config, hooks, and exec policies, add {project} as a trusted project in {root}/config.toml.'
        reply(frame, {'layers': [
            {'name': {'type': 'project', 'dotCodexFolder': str(project / '.codex')},
             'disabledReason': reason},
            {'name': {'type': 'user', 'file': str(root / 'config.toml')}, 'version': 'fixture'},
        ]})
    elif method == 'config/batchWrite':
        assert params['expectedVersion'] == 'fixture'
        assert params['edits'] == [{
            'keyPath': f'projects.{json.dumps(str(root / "ws"))}.trust_level',
            'value': 'untrusted',
            'mergeStrategy': 'replace',
        }]
        (root / 'untrusted').touch()
        reply(frame, {'status': 'ok'})
"#;

#[tokio::test]
async fn a_new_codex_workspace_with_project_config_needs_the_users_answer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    let workspace = path.join("ws");
    fs::create_dir_all(workspace.join(".codex")).unwrap();
    let fixture = path.join("codex");
    let src = include_str!("fixtures/run-codex.py").replace(
        "    elif method == 'model/list':",
        &format!("{TRUST_METHODS}    elif method == 'model/list':"),
    );
    fs::write(&fixture, src).unwrap();
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &path)
        .env("SYNCHORD_STATE_DIR", path.join("state"))
        .env("SYNCHORD_CODEX_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let call = |method, params| timeout(Duration::from_secs(25), client.call(method, params));
    let mut params = json!({"agent":"codex", "transport":"native", "workspacePath":workspace});
    let error = call("session.create", params.clone())
        .await
        .unwrap()
        .unwrap_err();
    let RpcTransportError::Remote {
        code: -32056,
        data: Some(mut scope),
        ..
    } = error
    else {
        panic!("expected the project trust request, got {error}");
    };
    assert_eq!(
        scope,
        json!({"workspacePath":workspace, "projectPaths":[workspace]})
    );
    let state = call("state.snapshot", json!({})).await.unwrap().unwrap();
    assert_eq!(state["projects"], json!([]));
    assert_eq!(state["sessions"], json!([]));
    let log = path.join("run-codex-requests.jsonl");
    assert!(!fs::read_to_string(&log).unwrap().contains("thread/start"));

    scope["decision"] = json!("untrusted");
    params["codexProjectTrust"] = scope;
    let opened = call("session.create", params).await.unwrap().unwrap();
    assert_eq!(opened["snapshot"]["workspacePath"], json!(workspace));
    let requests = fs::read_to_string(&log).unwrap();
    let saved = requests.find("config/batchWrite").unwrap();
    let launched = requests.find("thread/start").unwrap();
    assert!(saved < launched);
    assert!(path.join("untrusted").is_file());
    call("agentd.shutdown", json!({})).await.unwrap().unwrap();
    assert!(
        timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}

/// The stand-in's `codex execpolicy check`, as 0.171.0 answers: the files
/// in the order given, the first that fails to load named on stderr
/// ("failed to parse policy at <path>") and nothing after it read. A file
/// saying BROKEN is one Codex cannot load.
const EXECPOLICY: &str = r#"
if sys.argv[1:3] == ['execpolicy', 'check']:
    args = sys.argv[3:]
    rules = [args[i + 1] for i, arg in enumerate(args) if arg == '--rules']
    with open(os.path.join(os.environ['HOME'], 'execpolicy.jsonl'), 'a') as out:
        out.write(json.dumps(rules) + '\n')
    for path in rules:
        if 'BROKEN' in open(path).read():
            sys.stderr.write(f"Error: failed to parse policy at {path}\n\nCaused by:\n    starlark error: error: Parse error: unexpected new line, expected symbol ')'\n")
            sys.exit(1)
    print(json.dumps({'matchedRules': []}))
    sys.exit(0)
"#;

const USER_LAYER: &str = r#"
    elif method == 'config/read':
        reply(frame, {'layers': [
            {'name': {'type': 'user', 'file': str(root / '.codex' / 'config.toml')}, 'version': 'fixture'},
        ]})
"#;

/// When one rules file fails to load, Codex applies
/// none of them: a forbidden command runs. The list still showed the
/// forbidden rule as if it held, and said nothing about the broken file.
#[tokio::test]
async fn a_rules_file_codex_cannot_load_is_named_and_none_is_said_to_hold() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    let workspace = path.join("ws");
    fs::create_dir_all(&workspace).unwrap();
    let rules = path.join(".codex/rules");
    fs::create_dir_all(&rules).unwrap();
    fs::write(
        rules.join("default.rules"),
        "prefix_rule(pattern=[\"touch\"], decision=\"forbidden\")\n",
    )
    .unwrap();
    fs::write(
        rules.join("broken.rules"),
        "prefix_rule(pattern=[\"ls\"], decision=\"allow\"  # BROKEN\n",
    )
    .unwrap();
    let fixture = path.join("codex");
    let src = include_str!("fixtures/run-codex.py")
        .replacen(
            "if '--version' in sys.argv:",
            &format!("{EXECPOLICY}\nif '--version' in sys.argv:"),
            1,
        )
        .replace(
            "    elif method == 'model/list':",
            &format!("{USER_LAYER}    elif method == 'model/list':"),
        );
    fs::write(&fixture, src).unwrap();
    fs::set_permissions(&fixture, fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
        .arg("--stdio")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &path)
        .env("SYNCHORD_STATE_DIR", path.join("state"))
        .env("SYNCHORD_CODEX_PATH", &fixture)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (client, _inbox) = connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
    let read = async || {
        timeout(
            Duration::from_secs(25),
            client.call(
                "agent.permissions.read",
                json!({"agent": "codex", "workspacePath": workspace}),
            ),
        )
        .await
        .unwrap()
        .unwrap()
    };
    let file = |listing: &serde_json::Value, name: &str| {
        listing["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["path"] == json!(rules.join(name)))
            .unwrap_or_else(|| panic!("{name} is listed: {listing}"))
            .clone()
    };

    let listing = read().await;
    let default = file(&listing, "default.rules");
    assert_eq!(
        default["deny"],
        json!(["prefix_rule(pattern=[\"touch\"], decision=\"forbidden\")"])
    );
    let reason = default["codex"]["notAppliedReason"].as_str().unwrap();
    assert!(
        reason.contains(&format!(
            "{} fails to load",
            rules.join("broken.rules").display()
        )),
        "{reason}"
    );
    assert!(default["codex"].get("loadError").is_none(), "{default}");
    let broken = file(&listing, "broken.rules");
    let error = broken["codex"]["loadError"].as_str().unwrap();
    assert!(
        error.starts_with(&format!(
            "failed to parse policy at {}",
            rules.join("broken.rules").display()
        )) && error.contains("expected symbol ')'"),
        "{error}"
    );
    assert!(broken["codex"]["notAppliedReason"].is_string(), "{broken}");
    // The project's own layer is not in force: nothing is said of it.
    let project = listing["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["scope"] == "project")
        .unwrap();
    assert!(
        project["codex"].get("notAppliedReason").is_none(),
        "{project}"
    );

    // Mended, the rules hold again.
    fs::write(
        rules.join("broken.rules"),
        "prefix_rule(pattern=[\"ls\"], decision=\"allow\")\n",
    )
    .unwrap();
    let listing = read().await;
    for name in ["default.rules", "broken.rules"] {
        let file = file(&listing, name);
        assert!(file["codex"].get("notAppliedReason").is_none(), "{file}");
        assert!(file["codex"].get("loadError").is_none(), "{file}");
    }
    call_shutdown(&client).await;
    let _ = timeout(Duration::from_secs(10), child.wait()).await;
}

async fn call_shutdown(client: &synchord_protocol::RpcClient) {
    let _ = timeout(
        Duration::from_secs(10),
        client.call("agentd.shutdown", json!({})),
    )
    .await;
}
