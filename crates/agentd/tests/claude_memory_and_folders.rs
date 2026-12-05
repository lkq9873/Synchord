//! Claude Code's `/memory` and `/add-dir` through production dispatch: the
//! instruction files and auto memory `get_memory_dialog` lists, edited and
//! switched; folders given to one conversation as flag settings, kept across
//! its processes. An isolated stand-in `claude` that answers the way Claude
//! Code 2.1.284 did on 2026-10-04; no account, model or subscription use.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

/// Lists what is on disk as Claude Code does: the user's and the project's
/// `CLAUDE.md` even before they exist, auto memory as the user's settings say.
const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
if '--version' in sys.argv:
    print('2.1.284 (Claude Code)');sys.exit(0)
home=os.environ['HOME'];config=home+'/.claude';cwd=os.getcwd()
log=open(home+'/frames.jsonl','a')
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):
    send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
def dialog():
    try:auto=json.load(open(config+'/settings.json')).get('autoMemoryEnabled',True)
    except Exception:auto=True
    files=[{'kind':'user','path':config+'/CLAUDE.md','label':'User instructions','description':'Saved in ~/.claude/CLAUDE.md','exists':os.path.exists(config+'/CLAUDE.md')},
           {'kind':'project','path':cwd+'/CLAUDE.md','label':'Project instructions','description':'Checked in at ./CLAUDE.md','exists':os.path.exists(cwd+'/CLAUDE.md')}]
    folder=config+'/projects/ws/memory/'
    answer={'files':files,'folders':[],'auto_memory':{'enabled':auto,'toggleable':True,'status':'on' if auto else 'off'},
            'auto_dream':{'shown':False,'enabled':False,'toggleable':True,'status':'off','detail':''}}
    if auto:
        answer['folders']=[{'kind':'auto','path':folder,'label':'Open auto-memory folder','description':''}]
        answer['memories']=[{'name':'MEMORY.md','path':folder+'MEMORY.md','description':'Index of saved memories','type':None,'modified_ms':1.5}]
    return answer
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    log.write(json.dumps({'pid':os.getpid(),'frame':q})+'\n');log.flush()
    if q.get('type')=='control_request':
        rid=q.get('request_id');sub=q.get('request',{}).get('subtype')
        if sub=='initialize':
            control(rid,{'models':[{'value':'default','displayName':'Stand-in'}]})
        elif sub=='get_memory_dialog':
            control(rid,dialog())
        else:control(rid,{})
        continue
    if q.get('type')=='user':
        send({'type':'result','subtype':'success','result':'a model answered','is_error':False,'stop_reason':'completed'})
"#;

struct Harness {
    root: tempfile::TempDir,
    _child: Child,
    client: RpcClient,
    session_id: Value,
}

impl Harness {
    async fn new() -> Self {
        Self::with_project(false).await
    }
    async fn with_project(named: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let claude = root.path().join("claude");
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(root.path().join("ws")).unwrap();
        std::fs::create_dir_all(root.path().join("shared")).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_agentd"))
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        if named {
            rpc(&client,"project.add",json!({"workspacePath":root.path().join("ws"),"name":"Two folders","folders":[root.path().join("ws"),root.path().join("shared")]})).await.unwrap();
        }
        let created = rpc(
            &client,
            "session.create",
            json!({"workspacePath":root.path().join("ws"),"agent":"claude","transport":"native"}),
        )
        .await
        .unwrap();
        let commands = created["snapshot"]["commands"].as_array().unwrap();
        let action = |name: &str| {
            commands
                .iter()
                .find(|command| command["name"] == name)
                .unwrap_or_else(|| panic!("/{name} is offered"))["action"]["type"]
                .clone()
        };
        assert_eq!(action("memory"), "manage_memory_files");
        assert_eq!(action("add-dir"), "add_directory");
        let session_id = created["snapshot"]["sessionId"].clone();
        Self {
            root,
            _child: child,
            client,
            session_id,
        }
    }

    fn path(&self, relative: &str) -> String {
        self.root
            .path()
            .join(relative)
            .to_string_lossy()
            .into_owned()
    }

    async fn call(&self, method: &str, mut params: Value) -> Result<Value, String> {
        params["sessionId"] = self.session_id.clone();
        rpc(&self.client, method, params).await
    }

    /// What Synchord wrote to the stand-ins' input, with the process each
    /// went to.
    fn frames(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("frames.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// The folders each `apply_flag_settings` gave, in order, with the
    /// process that took them.
    fn folders_given(&self) -> Vec<(Value, Value)> {
        self.frames()
            .into_iter()
            .filter(|entry| entry["frame"]["request"]["subtype"] == "apply_flag_settings")
            .filter_map(|entry| {
                let folders =
                    entry["frame"]["request"]["settings"]["permissions"]["additionalDirectories"]
                        .clone();
                (!folders.is_null()).then(|| (entry["pid"].clone(), folders))
            })
            .collect()
    }
}

async fn rpc(client: &RpcClient, method: &str, params: Value) -> Result<Value, String> {
    timeout(Duration::from_secs(10), client.call(method, params))
        .await
        .unwrap()
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn memory_lists_edits_and_switches_without_a_model_call() {
    let h = Harness::new().await;
    for prompt in ["/memory", "/add-dir ../shared"] {
        let refused = h
            .call("turn.start", json!({"prompt": prompt}))
            .await
            .unwrap_err();
        assert!(refused.contains("not a prompt"), "{refused}");
    }
    std::fs::write(h.path("ws/CLAUDE.md"), "# Project\n").unwrap();
    let listing = h.call("session.memoryFiles.read", json!({})).await.unwrap();
    assert_eq!(listing["files"][0]["kind"], "user");
    assert_eq!(listing["files"][0]["exists"], false);
    assert_eq!(listing["files"][1]["kind"], "project");
    assert_eq!(listing["files"][1]["exists"], true);
    assert_eq!(listing["autoMemory"]["enabled"], true);
    assert_eq!(listing["memories"][0]["index"], true);

    // Only what was listed is read.
    let refused = h
        .call(
            "session.memoryFiles.readFile",
            json!({"path": h.path("ws/secret.md")}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("not one the Agent listed"), "{refused}");
    let project = h
        .call(
            "session.memoryFiles.readFile",
            json!({"path": h.path("ws/CLAUDE.md")}),
        )
        .await
        .unwrap();
    assert_eq!(project["content"], "# Project\n");
    let saved = h
        .call(
            "session.memoryFiles.writeFile",
            json!({"path": h.path("ws/CLAUDE.md"), "content": "# Project\nUse tabs.\n", "expectedVersion": project["version"]}),
        )
        .await
        .unwrap();
    assert_eq!(saved["content"], "# Project\nUse tabs.\n");
    let stale = h
        .call(
            "session.memoryFiles.writeFile",
            json!({"path": h.path("ws/CLAUDE.md"), "content": "# Mine\n", "expectedVersion": project["version"]}),
        )
        .await
        .unwrap_err();
    assert!(stale.contains("changed since it was opened"), "{stale}");
    assert_eq!(
        std::fs::read_to_string(h.path("ws/CLAUDE.md")).unwrap(),
        "# Project\nUse tabs.\n"
    );
    // The user's own, not written yet, is created where Claude Code reads it.
    let user = h
        .call(
            "session.memoryFiles.readFile",
            json!({"path": h.path(".claude/CLAUDE.md")}),
        )
        .await
        .unwrap();
    assert_eq!(user["exists"], false);
    h.call(
        "session.memoryFiles.writeFile",
        json!({"path": h.path(".claude/CLAUDE.md"), "content": "Be brief.\n", "expectedVersion": user["version"]}),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(h.path(".claude/CLAUDE.md")).unwrap(),
        "Be brief.\n"
    );

    // Auto memory is switched in the user's settings, as Claude Code's own
    // switch does, and the listing read again says so.
    std::fs::write(h.path(".claude/settings.json"), "{\"model\": \"opus\"}\n").unwrap();
    let off = h
        .call(
            "session.memoryFiles.setAutoMemory",
            json!({"enabled": false}),
        )
        .await
        .unwrap();
    assert_eq!(off["autoMemory"]["enabled"], false);
    assert!(off["memories"].as_array().unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(h.path(".claude/settings.json")).unwrap(),
        "{\n  \"model\": \"opus\",\n  \"autoMemoryEnabled\": false\n}\n"
    );
    assert!(
        !h.frames()
            .iter()
            .any(|entry| entry["frame"]["type"] == "user"),
        "no model call"
    );
}

#[tokio::test]
async fn folders_for_one_conversation_reach_every_process_it_starts() {
    let h = Harness::new().await;
    let shared = h.path("shared");
    let added = h
        .call(
            "session.directories.change",
            json!({"directory": "../shared"}),
        )
        .await
        .unwrap();
    assert_eq!(added["directories"], json!([shared]));
    assert_eq!(added["running"], true);
    let first = h.folders_given();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].1, json!([shared]));
    // The workspace itself, or a folder that is not there, is not added.
    for folder in ["src/..", "../missing"] {
        assert!(
            h.call("session.directories.change", json!({"directory": folder}))
                .await
                .is_err()
        );
    }
    assert_eq!(h.folders_given().len(), 1);

    // Another process for the same conversation is given them as it starts.
    h.call("session.close", json!({})).await.unwrap();
    let read = h.call("session.directories.read", json!({})).await.unwrap();
    assert_eq!(read["directories"], json!([shared]));
    assert_eq!(read["running"], false);
    h.call("session.open", json!({})).await.unwrap();
    let given = h.folders_given();
    assert_eq!(given.len(), 2);
    assert_ne!(given[0].0, given[1].0, "a new process");
    assert_eq!(given[1].1, json!([shared]));

    let removed = h
        .call(
            "session.directories.change",
            json!({"directory": shared, "remove": true}),
        )
        .await
        .unwrap();
    assert_eq!(removed["directories"], json!([]));
    assert_eq!(h.folders_given().last().unwrap().1, json!([]));
    assert!(
        !Path::new(&h.path("state/session-directories")).exists()
            || std::fs::read_dir(h.path("state/session-directories"))
                .unwrap()
                .next()
                .is_none()
    );
    // Kept in a settings file instead, the folder is Claude Code's to read.
    let rules = rpc(
        &h.client,
        "agent.permissions.directory",
        json!({"agent":"claude","workspacePath":h.path("ws"),"scope":"local","directory":"../shared"}),
    )
    .await
    .unwrap();
    assert_eq!(rules["files"][0]["additionalDirectories"], json!([shared]));
}

#[tokio::test]
async fn named_project_folders_are_applied_before_claude_accepts_the_first_message() {
    let h = Harness::with_project(true).await;
    assert_eq!(
        h.folders_given().last().unwrap().1,
        json!([h.path("shared")])
    );
    assert!(!h.frames().iter().any(|q| q["frame"]["type"] == "user"));
    h.call("session.close", json!({})).await.unwrap();
    h.call("session.open", json!({})).await.unwrap();
    assert_eq!(
        h.folders_given().last().unwrap().1,
        json!([h.path("shared")])
    );
    rpc(&h.client, "agentd.shutdown", json!({})).await.unwrap();
}
