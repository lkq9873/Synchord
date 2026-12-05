//! `agent.*`: each Agent's own settings read and changed with none of its
//! conversations open, through production dispatch, for the settings
//! window's page of that Agent. Stand-in Agents in this test's own HOME; no
//! account, no model. Each stand-in logs what it was started with and asked,
//! so a test can say no conversation was begun: no prompt reached Claude
//! Code, no Codex thread and no Grok Build session was started.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys, json, os
if '--version' in sys.argv:
    print('2.1.329 (Claude Code)'); sys.exit(0)
home = os.environ['HOME']; cwd = os.getcwd()
with open(home + '/claude-runs.jsonl', 'a') as log:
    log.write(json.dumps({'args': sys.argv[1:], 'cwd': cwd}) + '\n')
def load(p):
    try: return json.load(open(p))
    except Exception: return {}
user_path = home + '/.claude/settings.json'
if '--output-format' in sys.argv and sys.argv[sys.argv.index('--output-format') + 1] == 'json':
    # Claude Code's own /import, answered locally as 2.1.329 does.
    prompt = sys.argv[-1]
    if '--dry-run' in prompt:
        text = 'Dry run — would import 1 items:\n  ✓ would add MCP server fixture (user)'
    else:
        open(home + '/imported', 'w').write(prompt)
        text = 'Imported 1 item.'
    print(json.dumps({'is_error': False, 'num_turns': 0, 'result': text})); sys.exit(0)
def settings_reply():
    user = load(user_path); proj = load(cwd + '/.claude/settings.json'); local = load(cwd + '/.claude/settings.local.json')
    sources = [{'source': 'userSettings', 'settings': user}, {'source': 'projectSettings', 'settings': proj},
               {'source': 'localSettings', 'settings': local}]
    eff = {}; eff.update(user); eff.update(proj); eff.update(local)
    if '--settings' in sys.argv:
        flag = json.loads(sys.argv[sys.argv.index('--settings') + 1])
        sources.append({'source': 'flagSettings', 'settings': flag}); eff.update(flag)
    return {'effective': eff, 'sources': sources}
def memory_reply():
    on = load(user_path).get('autoMemoryEnabled', True)
    return {'files': [
        {'kind': 'user', 'path': home + '/.claude/CLAUDE.md', 'label': 'User instructions', 'exists': os.path.exists(home + '/.claude/CLAUDE.md')},
        {'kind': 'project', 'path': cwd + '/CLAUDE.md', 'label': 'Project instructions', 'exists': os.path.exists(cwd + '/CLAUDE.md')}],
        'folders': [{'kind': 'auto', 'path': home + '/.claude/projects/ws/memory/'}] if on else [],
        'auto_memory': {'enabled': on, 'toggleable': True, 'status': 'on' if on else 'off'}}
for line in sys.stdin:
    q = json.loads(line)
    if q.get('type') == 'user':
        open(home + '/claude-prompted', 'a').write(line)
        continue
    if q.get('type') != 'control_request': continue
    sub = q['request']['subtype']
    # Its own commands as 2.1.329 names them, and the model a conversation needs.
    answer = {'initialize': lambda: {'models': [{'value': 'default', 'displayName': 'Stand-in'}],
                                     'commands': [{'name': 'config'}, {'name': 'import'},
                                                  {'name': 'review', 'description': 'Review a pull request', 'argumentHint': '[PR]'},
                                                  {'name': 'clear'}]},
              'get_settings': settings_reply, 'get_memory_dialog': memory_reply}.get(sub, lambda: {})()
    print(json.dumps({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': q['request_id'], 'response': answer}}), flush=True)
"#;

const CODEX: &str = r#"#!/usr/bin/python3
import sys, json, os
if '--version' in sys.argv:
    print('codex-cli 0.171.0'); sys.exit(0)
home = os.environ['HOME']; stored = home + '/codex-config.json'
def log(v):
    with open(home + '/codex-calls.jsonl', 'a') as out: out.write(json.dumps(v) + '\n')
log({'argv': sys.argv[1:], 'pid': os.getpid()})
def config():
    return json.load(open(stored)) if os.path.exists(stored) else {'features': {'memories': False}, 'memories': None}
def send(v): print(json.dumps(v), flush=True)
def reply(q, v): send({'id': q['id'], 'result': v})
for line in sys.stdin:
    q = json.loads(line); m = q.get('method'); p = q.get('params') or {}
    log({'method': m, 'params': p, 'pid': os.getpid()})
    if 'id' not in q: continue
    if m == 'initialize': reply(q, {'userAgent': 'stand-in'})
    elif m == 'experimentalFeature/list':
        on = (config().get('features') or {}).get('prevent_idle_sleep', False)
        reply(q, {'data': [
            {'name': 'prevent_idle_sleep', 'stage': 'beta', 'enabled': on, 'defaultEnabled': False, 'displayName': 'Prevent sleep while running', 'description': 'Keep the computer awake.'},
            {'name': 'goals', 'stage': 'stable', 'enabled': True, 'defaultEnabled': True, 'displayName': None}], 'nextCursor': None})
    elif m == 'config/batchWrite':
        assert p['reloadUserConfig'] is True
        c = config()
        for edit in p['edits']:
            section, key = edit['keyPath'].split('.', 1)
            c[section] = c.get(section) or {}
            c[section][key] = edit['value']
        json.dump(c, open(stored, 'w')); reply(q, {'status': 'ok'})
    elif m == 'config/read': reply(q, {'config': config(), 'origins': {}})
    elif m == 'memory/reset':
        open(home + '/codex-memories-reset', 'w').write('yes'); reply(q, {})
    elif m == 'externalAgentConfig/detect':
        reply(q, {'items': [{'itemType': 'AGENTS_MD', 'description': 'Copy CLAUDE.md to AGENTS.md', 'cwd': (p.get('cwds') or [None])[0], 'details': {}}], 'connectors': []})
    elif m == 'externalAgentConfig/import':
        reply(q, {'importId': 'import-7'})
        send({'method': 'externalAgentConfig/import/completed', 'params': {'importId': 'import-7', 'itemTypeResults': [
            {'itemType': 'AGENTS_MD', 'successes': [{'source': 'CLAUDE.md', 'target': 'AGENTS.md'}], 'failures': []}]}})
    else: reply(q, {})
"#;

const GROK: &str = r#"#!/usr/bin/python3
import sys, json, os
if '--version' in sys.argv:
    print('grok 1.0.89 (stand-in)'); sys.exit(0)
home = os.environ['HOME']; stored = home + '/grok-opt-out'
def log(v):
    with open(home + '/grok-calls.jsonl', 'a') as out: out.write(json.dumps(v) + '\n')
log({'argv': sys.argv[1:]})
if sys.argv[1:3] != ['agent', 'stdio']: sys.exit(0)
def opted_out(): return not os.path.exists(stored) or open(stored).read() == 'out'
def reply(q, v): print(json.dumps({'jsonrpc': '2.0', 'id': q['id'], 'result': v}), flush=True)
for line in sys.stdin:
    q = json.loads(line); m = q.get('method'); p = q.get('params') or {}
    log({'method': m, 'params': p})
    if 'id' not in q: continue
    # What 1.0.52 named before a session, in part.
    if m == 'initialize': reply(q, {'protocolVersion': 1, 'agentCapabilities': {}, '_meta': {'availableCommands': [
        {'name': 'compact', 'description': 'Compact the conversation'},
        {'name': 'always-approve', 'description': 'Approve every tool call'},
        {'name': 'deep-research', 'description': 'Research a question', 'input': {'hint': '<question>'}},
        {'name': 'goal', 'description': 'Work toward a goal'}]}})
    elif m == '_x.ai/auth/info': reply(q, {'email': 'person@example.com', 'codingDataRetentionOptOut': opted_out()})
    elif m == '_x.ai/privacy/setCodingDataRetention':
        open(stored, 'w').write('out' if p['codingDataRetentionOptOut'] else 'in')
        reply(q, {'codingDataRetentionOptOut': opted_out()})
    else: reply(q, {})
"#;

const MUSE: &str = r#"#!/usr/bin/python3
import sys, json, os
if '--version' in sys.argv:
    print('1.4.24'); sys.exit(0)
home = os.environ['HOME']; stored = home + '/muse-settings.json'
with open(home + '/muse-runs.jsonl', 'a') as log:
    log.write(json.dumps({'args': sys.argv[1:], 'cwd': os.getcwd()}) + '\n')
assert os.environ.get('MUSE_NO_AUTO_UPDATE') == '1', 'must not update while asked'
if sys.argv[1:4] == ['config', 'status', '--json']:
    print(json.dumps({'generation': 'sha256:a0cf', 'schema_version': 1, 'sources': [
        {'plane': 'defaults', 'source_class': 'system_file', 'state': 'absent'}]})); sys.exit(0)
if sys.argv[1:3] == ['model-profile', 'show']:
    print('model: ' + sys.argv[3] + '\nreasoning_effort: medium'); sys.exit(0)
if sys.argv[1:2] != ['serve']: sys.exit(0)
def values(): return json.load(open(stored)) if os.path.exists(stored) else {}
def reply(q, v): print(json.dumps({'jsonrpc': '2.0', 'id': q['id'], 'result': v}), flush=True)
for line in sys.stdin:
    q = json.loads(line); m = q.get('method'); p = q.get('params') or {}
    if 'id' not in q: continue
    if m == 'initialize': reply(q, {'schema': {'version': 1}, 'serverInfo': {'name': 'muse', 'version': '1.4.24'}})
    elif m == 'settings/readSchema':
        reply(q, {'schemaVersion': 1, 'keys': {'model': {'type': 'string'},
            'reasoning_effort': {'type': 'string', 'enum': ['minimal', 'low', 'medium', 'high']},
            'contributor_mode_enabled': {'type': 'boolean', 'hidden': True}}})
    elif m == 'settings/read': reply(q, {'schemaVersion': 1, 'values': values()})
    elif m == 'settings/writeValue':
        v = values()
        if p.get('value') is None: v.pop(p['keyPath'], None)
        else: v[p['keyPath']] = p['value']
        json.dump(v, open(stored, 'w')); reply(q, {'keyPath': p['keyPath'], 'effectiveValue': p.get('value')})
    else: reply(q, {})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    _inbox: RpcInbox,
}

impl Harness {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"));
        for (name, source, variable) in [
            ("claude", CLAUDE, "SYNCHORD_CLAUDE_PATH"),
            ("codex", CODEX, "SYNCHORD_CODEX_PATH"),
            ("grok", GROK, "SYNCHORD_GROK_PATH"),
            ("muse", MUSE, "SYNCHORD_MUSE_PATH"),
        ] {
            let entry = root.path().join("bin").join(name);
            std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
            std::fs::write(&entry, source).unwrap();
            std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
            command.env(variable, &entry);
        }
        std::fs::create_dir_all(root.path().join("ws")).unwrap();
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        Self {
            root,
            child,
            client,
            _inbox: inbox,
        }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.root.path().join(name)
    }

    fn workspace(&self) -> String {
        self.path("ws").to_string_lossy().into_owned()
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        tokio::time::timeout(Duration::from_secs(30), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} answered in time"))
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    async fn refused(&self, method: &str, params: Value) -> String {
        match tokio::time::timeout(Duration::from_secs(30), self.client.call(method, params))
            .await
            .unwrap_or_else(|_| panic!("{method} answered in time"))
        {
            Ok(value) => panic!("{method} was not refused: {value}"),
            Err(error) => error.to_string(),
        }
    }

    fn lines(&self, name: &str) -> Vec<Value> {
        std::fs::read_to_string(self.path(name))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn stop(mut self) {
        let _ = self.child.kill().await;
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[tokio::test]
async fn claude_codes_settings_memory_and_import_need_no_conversation() {
    let harness = Harness::new().await;
    let ws = harness.workspace();
    write(
        &harness.path(".claude/settings.json"),
        r#"{"model": "sonnet", "autoMemoryEnabled": true, "env": {"TOKEN": "secret"}}"#,
    );
    write(
        &harness.path("ws/.claude/settings.json"),
        r#"{"cleanupPeriodDays": 14}"#,
    );
    write(&harness.path("ws/CLAUDE.md"), "# Project\n");

    // No folder: the person's own file, read without starting Claude Code.
    let own = harness.call("agent.claudeSettings.read", json!({})).await;
    assert_eq!(own["values"]["model"], "sonnet");
    assert!(own["values"].get("env").is_none(), "{own}");
    assert_eq!(own["sources"].as_array().unwrap().len(), 1);
    assert!(harness.lines("claude-runs.jsonl").is_empty());

    // A folder: Claude Code's own resolution there, its hooks and servers
    // left off and that layer of the probe's taken out.
    let read = harness
        .call("agent.claudeSettings.read", json!({"workspacePath": ws}))
        .await;
    assert_eq!(read["values"]["model"], "sonnet");
    assert_eq!(read["values"]["cleanupPeriodDays"], 14);
    assert!(read["values"].get("disableAllHooks").is_none(), "{read}");
    let scopes: Vec<&str> = read["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source["scope"].as_str().unwrap())
        .collect();
    assert_eq!(scopes, ["user", "project", "local"]);
    let runs = harness.lines("claude-runs.jsonl");
    let args: Vec<&str> = runs[0]["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    for flag in ["--no-session-persistence", "--strict-mcp-config"] {
        assert!(args.contains(&flag), "{args:?}");
    }
    // Its own layer turns hooks off and blanks what runs for credentials.
    let layer = args.iter().position(|arg| *arg == "--settings").unwrap() + 1;
    let layer: Value = serde_json::from_str(args[layer]).unwrap();
    assert_eq!(layer["disableAllHooks"], true, "{layer}");
    assert_eq!(layer["apiKeyHelper"], "", "{layer}");
    assert_eq!(layer["env"]["CLAUDE_CODE_USE_BEDROCK"], "", "{layer}");
    assert_eq!(runs[0]["cwd"], ws);

    // One key written to the folder's local file.
    let written = harness
        .call(
            "agent.claudeSettings.set",
            json!({"workspacePath": ws, "key": "model", "scope": "local", "value": "haiku"}),
        )
        .await;
    assert_eq!(written["previousEffective"], "sonnet");
    assert_eq!(written["effective"], "haiku");
    let local: Value = serde_json::from_str(
        &std::fs::read_to_string(harness.path("ws/.claude/settings.local.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(local["model"], "haiku");
    // A project's own files need the project; credentials are never written.
    let refused = harness
        .refused(
            "agent.claudeSettings.set",
            json!({"key": "model", "scope": "project", "value": "opus"}),
        )
        .await;
    assert!(refused.contains("Choose a project"), "{refused}");
    let refused = harness
        .refused(
            "agent.claudeSettings.set",
            json!({"key": "env", "scope": "user", "value": {"TOKEN": "x"}}),
        )
        .await;
    assert!(refused.contains("not a Claude Code setting"), "{refused}");

    // The memory dialog's files, opened only as listed for that folder.
    let memory = harness
        .call(
            "agent.memoryFiles.read",
            json!({"agent": "claude", "workspacePath": ws}),
        )
        .await;
    assert_eq!(memory["agent"], "claude");
    assert_eq!(memory["autoMemory"]["enabled"], true);
    let project = format!("{ws}/CLAUDE.md");
    let file = harness
        .call(
            "agent.memoryFiles.readFile",
            json!({"agent": "claude", "workspacePath": ws, "path": project}),
        )
        .await;
    assert_eq!(file["content"], "# Project\n");
    let saved = harness
        .call(
            "agent.memoryFiles.writeFile",
            json!({"agent": "claude", "workspacePath": ws, "path": project,
                   "content": "# Project\nUse tabs.\n", "expectedVersion": file["version"]}),
        )
        .await;
    assert_eq!(saved["content"], "# Project\nUse tabs.\n");
    let elsewhere = harness.path(".bashrc").to_string_lossy().into_owned();
    let refused = harness
        .refused(
            "agent.memoryFiles.readFile",
            json!({"agent": "claude", "workspacePath": ws, "path": elsewhere}),
        )
        .await;
    assert!(refused.contains("not one the Agent listed"), "{refused}");
    // Auto memory switched in the person's own settings, read back.
    let switched = harness
        .call(
            "agent.memoryFiles.setAutoMemory",
            json!({"agent": "claude", "workspacePath": ws, "enabled": false}),
        )
        .await;
    assert_eq!(switched["autoMemory"]["enabled"], false);
    let user: Value = serde_json::from_str(
        &std::fs::read_to_string(harness.path(".claude/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(user["autoMemoryEnabled"], false);
    assert_eq!(user["env"]["TOKEN"], "secret");

    // Its own /import, previewed and then run once confirmed.
    let preview = harness
        .call(
            "agent.claudeImport.preview",
            json!({"workspacePath": ws, "source": "codex"}),
        )
        .await;
    assert!(
        preview["text"].as_str().unwrap().starts_with("Dry run"),
        "{preview}"
    );
    let confirmation = preview["confirmation"].as_str().unwrap().to_owned();
    let refused = harness
        .refused(
            "agent.claudeImport.run",
            json!({"workspacePath": ws, "source": "codex", "confirmation": confirmation, "confirmed": false}),
        )
        .await;
    assert!(refused.contains("confirm"), "{refused}");
    let ran = harness
        .call(
            "agent.claudeImport.run",
            json!({"workspacePath": ws, "source": "codex", "confirmation": confirmation, "confirmed": true}),
        )
        .await;
    assert_eq!(ran["text"], "Imported 1 item.");

    // Nothing here was a conversation: no prompt ever reached Claude Code.
    assert!(!harness.path("claude-prompted").exists());
    harness.stop().await;
}

#[tokio::test]
async fn codex_features_memories_and_import_need_no_conversation() {
    let harness = Harness::new().await;
    let ws = harness.workspace();

    let features = harness
        .call("agent.experimentalFeatures.read", json!({"agent": "codex"}))
        .await;
    let names: Vec<&str> = features["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|feature| feature["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["prevent_idle_sleep"]);
    let switched = harness
        .call(
            "agent.experimentalFeatures.set",
            json!({"agent": "codex", "enablement": {"prevent_idle_sleep": true}}),
        )
        .await;
    assert_eq!(switched["features"][0]["enabled"], true);
    let refused = harness
        .refused(
            "agent.experimentalFeatures.set",
            json!({"agent": "codex", "enablement": {"goals": false}}),
        )
        .await;
    assert!(
        refused.contains("no experimental feature named goals"),
        "{refused}"
    );

    let memories = harness
        .call(
            "agent.memories.read",
            json!({"agent": "codex", "workspacePath": ws}),
        )
        .await;
    assert_eq!(
        memories["settings"],
        json!({"enabled": false, "useMemories": true, "generateMemories": true})
    );
    let enabled = harness
        .call("agent.memories.enable", json!({"agent": "codex"}))
        .await;
    assert_eq!(enabled["settings"]["enabled"], true);
    let updated = harness
        .call(
            "agent.memories.update",
            json!({"agent": "codex", "useMemories": false}),
        )
        .await;
    assert_eq!(updated["configSaved"], true);
    assert_eq!(updated["settings"]["useMemories"], false);
    assert!(updated.get("currentThreadGenerationApplied").is_none());
    let refused = harness
        .refused(
            "agent.memories.reset",
            json!({"agent": "codex", "confirm": false}),
        )
        .await;
    assert!(refused.contains("Confirm"), "{refused}");
    let reset = harness
        .call(
            "agent.memories.reset",
            json!({"agent": "codex", "confirm": true}),
        )
        .await;
    assert_eq!(reset["reset"], true);
    assert!(harness.path("codex-memories-reset").exists());
    let refused = harness
        .refused("agent.memories.read", json!({"agent": "claude"}))
        .await;
    assert!(refused.contains("not offered for this Agent"), "{refused}");

    let detected = harness
        .call(
            "agent.import.detect",
            json!({"agent": "codex", "workspacePath": ws}),
        )
        .await;
    assert_eq!(detected["items"][0]["kind"], "agents_md");
    let ran = harness
        .call(
            "agent.import.run",
            json!({"agent": "codex", "workspacePath": ws, "items": [0]}),
        )
        .await;
    assert_eq!(ran["results"][0]["imported"][0]["target"], "AGENTS.md");
    // Another folder's detection is not this one's.
    let refused = harness
        .refused("agent.import.run", json!({"agent": "codex", "items": [0]}))
        .await;
    assert!(
        refused.contains("Look for what to import again"),
        "{refused}"
    );

    // No thread was started for any of it.
    let calls = harness.lines("codex-calls.jsonl");
    assert!(
        calls
            .iter()
            .all(|call| !call["method"].as_str().unwrap_or("").starts_with("thread/")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|call| call["method"] == "config/batchWrite")
    );
    harness.stop().await;
}

#[tokio::test]
async fn grok_builds_settings_files_and_coding_data_need_no_conversation() {
    let harness = Harness::new().await;
    let ws = harness.workspace();
    write(
        &harness.path(".grok/config.toml"),
        "[memory]\nenabled = true\n\n[compat.claude]\nrules = false\n",
    );
    write(&harness.path("ws/AGENTS.md"), "# Rules\n");

    let own = harness.call("agent.grokSettings.read", json!({})).await;
    assert_eq!(own["values"]["compat.claude.rules"], false);
    assert_eq!(own["sources"].as_array().unwrap().len(), 1);
    let project = harness
        .call("agent.grokSettings.read", json!({"workspacePath": ws}))
        .await;
    assert_eq!(project["sources"][1]["scope"], "project");
    let refused = harness
        .refused(
            "agent.grokSettings.set",
            json!({"key": "compat.claude.skills", "scope": "project", "value": false}),
        )
        .await;
    assert!(refused.contains("Choose a project"), "{refused}");
    let written = harness
        .call(
            "agent.grokSettings.set",
            json!({"workspacePath": ws, "key": "compat.claude.skills", "scope": "project", "value": false}),
        )
        .await;
    assert_eq!(written["readBack"], false);
    assert!(
        std::fs::read_to_string(harness.path("ws/.grok/config.toml"))
            .unwrap()
            .contains("skills = false")
    );

    let memory = harness
        .call(
            "agent.memoryFiles.read",
            json!({"agent": "grok", "workspacePath": ws}),
        )
        .await;
    let agents = format!("{ws}/AGENTS.md");
    assert!(
        memory["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file["path"] == agents.as_str() && file["exists"] == true),
        "{memory}"
    );
    assert_eq!(memory["autoMemory"]["enabled"], true);
    assert_eq!(memory["autoMemory"]["toggleable"], false);
    assert!(memory["notesUnavailable"].as_str().is_some());
    let file = harness
        .call(
            "agent.memoryFiles.readFile",
            json!({"agent": "grok", "workspacePath": ws, "path": agents}),
        )
        .await;
    assert_eq!(file["content"], "# Rules\n");
    let refused = harness
        .refused(
            "agent.memoryFiles.setAutoMemory",
            json!({"agent": "grok", "workspacePath": ws, "enabled": false}),
        )
        .await;
    assert!(refused.contains("Only Claude Code"), "{refused}");

    let privacy = harness
        .call("agent.privacy.read", json!({"agent": "grok"}))
        .await;
    assert_eq!(
        privacy,
        json!({"signedIn": true, "codingDataOptedIn": false})
    );
    let changed = harness
        .call(
            "agent.privacy.set",
            json!({"agent": "grok", "codingDataOptedIn": true}),
        )
        .await;
    assert_eq!(changed["codingDataOptedIn"], true);
    let calls = harness.lines("grok-calls.jsonl");
    assert!(
        calls
            .iter()
            .any(|call| call["method"] == "_x.ai/privacy/setCodingDataRetention")
    );
    // No session was made in Grok Build for any of it.
    assert!(
        calls.iter().all(|call| !call["method"]
            .as_str()
            .unwrap_or("")
            .starts_with("session/")),
        "{calls:?}"
    );

    let preview = harness.call("agent.grokImport.preview", json!({})).await;
    assert_eq!(preview["empty"], true);
    let refused = harness
        .refused("agent.grokImport.run", json!({"confirmed": false}))
        .await;
    assert!(refused.contains("Confirm"), "{refused}");
    harness.stop().await;
}

#[tokio::test]
async fn muse_codes_settings_files_and_health_need_no_conversation() {
    let harness = Harness::new().await;
    let ws = harness.workspace();

    let settings = harness.call("agent.museSettings.read", json!({})).await;
    assert_eq!(settings["contributorMode"], false);
    assert!(settings.get("conversationContributorMode").is_none());
    assert_eq!(settings["keys"].as_array().unwrap().len(), 3);
    let set = harness
        .call(
            "agent.museSettings.setKey",
            json!({"key": "reasoning_effort", "value": "low"}),
        )
        .await;
    assert_eq!(set["values"]["reasoning_effort"], "low");
    let contributor = harness
        .call("agent.museSettings.set", json!({"contributorMode": true}))
        .await;
    assert_eq!(contributor["contributorMode"], true);

    let memory = harness
        .call(
            "agent.memoryFiles.read",
            json!({"agent": "muse", "workspacePath": ws}),
        )
        .await;
    assert!(
        memory["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file["path"] == format!("{ws}/AGENTS.md").as_str()),
        "{memory}"
    );

    let health = harness
        .call(
            "agent.museMaintenance.read",
            json!({"workspacePath": ws, "model": "muse-spark-1.2"}),
        )
        .await;
    assert_eq!(health["version"], "1.4.24");
    assert_eq!(health["config"]["generation"], "sha256:a0cf");
    assert_eq!(health["modelProfile"]["model"], "muse-spark-1.2");
    let runs = harness.lines("muse-runs.jsonl");
    assert!(
        runs.iter()
            .any(|run| run["args"][0] == "config" && run["cwd"] == ws.as_str()),
        "{runs:?}"
    );
    let unnamed = harness.call("agent.museMaintenance.read", json!({})).await;
    assert!(unnamed.get("modelProfile").is_none());
    assert!(
        unnamed["note"]
            .as_str()
            .unwrap()
            .contains("No model was named")
    );

    let preview = harness
        .call("agent.museImport.preview", json!({"source": "claude_code"}))
        .await;
    assert_eq!(preview["empty"], true);
    harness.stop().await;
}

#[tokio::test]
async fn every_agents_commands_are_its_conversations_without_one() {
    let harness = Harness::new().await;
    let ws = harness.workspace();
    let named = |read: &Value, name: &str| {
        read["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|command| command["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("/{name} is listed: {read}"))
    };

    // Claude Code: its own, named in the folder, and Synchord's.
    let claude = harness
        .call(
            "agent.commands",
            json!({"agent": "claude", "workspacePath": ws}),
        )
        .await;
    assert_eq!(claude["agent"], "claude");
    assert_eq!(claude["workspacePath"], ws);
    assert!(claude.get("incomplete").is_none(), "{claude}");
    assert_eq!(
        named(&claude, "import")["action"]["type"],
        "import_claude_setup"
    );
    assert_eq!(named(&claude, "review")["inputHint"], "[PR]");
    assert_eq!(named(&claude, "clear")["action"]["type"], "unavailable");
    assert_eq!(
        named(&claude, "config")["action"]["type"],
        "manage_agent_settings"
    );
    let runs = harness.lines("claude-runs.jsonl");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["cwd"], ws);
    assert!(!harness.path("claude-prompted").exists());
    // Without a folder it is not asked; Synchord's part is listed, and why
    // the rest is not.
    let bare = harness
        .call("agent.commands", json!({"agent": "claude"}))
        .await;
    assert!(
        bare["incomplete"]
            .as_str()
            .unwrap()
            .contains("choose a project"),
        "{bare}"
    );
    assert!(bare.get("workspacePath").is_none());
    assert_eq!(
        named(&bare, "memory")["action"]["type"],
        "manage_memory_files"
    );
    assert_eq!(harness.lines("claude-runs.jsonl").len(), 1);

    // Grok Build: what it names before a session, and Synchord's; no session.
    let grok = harness
        .call(
            "agent.commands",
            json!({"agent": "grok", "workspacePath": ws}),
        )
        .await;
    assert!(grok.get("workspacePath").is_none());
    assert_eq!(named(&grok, "goal")["action"]["type"], "manage_goal");
    assert_eq!(named(&grok, "deep-research")["inputHint"], "<question>");
    assert_eq!(
        named(&grok, "always-approve")["action"]["type"],
        "unavailable"
    );
    assert_eq!(
        named(&grok, "settings")["action"]["type"],
        "manage_grok_settings"
    );
    assert_eq!(named(&grok, "privacy")["action"]["type"], "manage_privacy");
    assert!(grok["incomplete"].as_str().unwrap().contains("skills"));
    let calls: Vec<Value> = harness
        .lines("grok-calls.jsonl")
        .into_iter()
        .filter_map(|call| call.get("method").cloned())
        .collect();
    assert_eq!(calls, [json!("initialize")]);

    // Codex and Muse Code: Synchord's lists, and nothing started.
    let codex = harness
        .call("agent.commands", json!({"agent": "codex"}))
        .await;
    assert_eq!(
        named(&codex, "experimental")["action"]["type"],
        "manage_experimental_features"
    );
    assert!(codex.get("incomplete").is_none());
    let muse = harness
        .call("agent.commands", json!({"agent": "muse"}))
        .await;
    assert_eq!(
        named(&muse, "settings")["action"]["type"],
        "manage_agent_settings"
    );
    assert!(harness.lines("codex-calls.jsonl").is_empty());
    assert!(harness.lines("muse-runs.jsonl").is_empty());

    // Antigravity: Synchord's controls; its server is not asked.
    let antigravity = harness
        .call("agent.commands", json!({"agent": "antigravity"}))
        .await;
    assert_eq!(
        named(&antigravity, "permission-rules")["action"]["type"],
        "manage_permissions"
    );
    assert!(
        antigravity["incomplete"]
            .as_str()
            .unwrap()
            .contains("conversations")
    );

    // A conversation of Claude Code in the folder lists the same commands.
    let created = harness
        .call(
            "session.create",
            json!({"agent": "claude", "workspacePath": ws, "transport": "native"}),
        )
        .await;
    assert_eq!(created["snapshot"]["commands"], claude["commands"]);
    harness.stop().await;
}
