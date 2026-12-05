//! Muse Code's `/settings` in a Synchord conversation: its contributor mode,
//! read and switched in Muse's own settings, through the real adapter and an
//! isolated stdio host. No account or model request is used.
//!
//! Muse Code 1.4.6 hides each model's `-contributor` twin and
//! runs it instead when `contributor_mode_enabled` is on; its `/settings`
//! changes that key. The peer below answers MSP's experimental settings
//! methods with 1.4.6's shapes, keeping the value in a file in this test's
//! own `HOME` the way Muse keeps it in `settings.json`.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

const FIXTURE: &str = r#"#!/usr/bin/python3
import sys,json,os
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)
assert os.environ.get('MUSE_NO_AUTO_UPDATE') == '1', 'must not update while asked'
if '--version' in sys.argv: print(os.environ.get('FIXTURE_VERSION','1.4.6'));sys.exit(0)
home=os.environ['HOME'];log=home+'/calls.jsonl';stored=home+'/muse-settings.json'
offered=os.environ.get('FIXTURE_NO_CONTRIBUTOR','')!='1'
open(log,'a').write(json.dumps({'method':'#argv','params':sys.argv[1:],'pid':os.getpid()})+'\n')
def send(v):print(json.dumps(v),flush=True)
def reply(q,v):send({'jsonrpc':'2.0','id':q['id'],'result':v})
def fail(q,code,message):send({'jsonrpc':'2.0','id':q['id'],'error':{'code':code,'message':message}})
def values():
 return json.load(open(stored)) if os.path.exists(stored) else {}
experimental=False
for line in sys.stdin:
 q=json.loads(line);m=q.get('method');p=q.get('params',{})
 open(log,'a').write(json.dumps({'method':m,'params':p,'pid':os.getpid()})+'\n')
 if m=='initialize':
  experimental=bool(p.get('capabilities',{}).get('experimentalApi'))
  reply(q,{'schema':{'version':1},'serverInfo':{'name':'muse','version':'1.4.6'}})
 elif m=='session/start':
  sid='fixture-'+str(os.getpid());model=p.get('modelId') or 'muse-wonder-1.0'
  # Signed in, Muse names the session's model before answering -- the base
  # model's id on a contributor host too (1.4.24, measured 2026-11-20).
  send({'jsonrpc':'2.0','method':'session/modelChanged','params':{'sessionId':sid,'modelId':model,'providerId':'meta','source':'user'}})
  reply(q,{'session':{'sessionId':sid,'modelId':model,'providerId':'meta','approvalMode':{'mode':'promptUnmatched'},'status':'idle'}})
 elif m=='session/resume':
  # A resumed session names the host's default rather than its own model.
  reply(q,{'session':{'sessionId':p['sessionId'],'modelId':'muse-wonder-1.0','providerId':'meta','approvalMode':{'mode':'promptUnmatched'},'status':'idle'}})
 elif m=='model/list':
  reply(q,{'providerId':'meta','profileId':'tbh','source':'providerCatalog','models':[
    {'modelId':'muse-spark-1.3','displayLabel':'muse-spark-1.3','releaseDate':'2026-09-02'},
    {'modelId':'muse-wonder-1.0','displayLabel':'muse-wonder-1.0','releaseDate':'2026-10-12','isDefault':True}]})
 elif m.startswith('settings/') and not experimental:
  fail(q,-32601,'method not found: '+m)
 elif m=='settings/readSchema':
  # The 1.4.24 schema (isolated home, 2026-11-23): ten keys.
  keys={'model':{'type':'string'},'provider':{'type':'string'},
   'reasoning_effort':{'type':'string','enum':['none','minimal','low','medium','high','xhigh','max','ultra']},
   'permissions.default_profile':{'type':'string'},
   'run.system_prompt_append':{'type':'string'},
   'run.workflow_trigger_mode':{'type':'string','enum':['auto','explicit','off']},
   'tools.artifact.enabled':{'type':'boolean'},
   'tools.web_fetch.enabled':{'type':'boolean'},
   'tools.web_search.mode':{'type':'string','enum':['client','hosted','off']}}
  if offered: keys['contributor_mode_enabled']={'type':'boolean','hidden':True}
  reply(q,{'schemaVersion':1,'keys':keys})
 elif m=='settings/read':
  reply(q,{'schemaVersion':1,'values':values()})
 elif m=='settings/writeValue':
  key=p.get('keyPath')
  if not offered and key=='contributor_mode_enabled': fail(q,-32602,'unknown key')
  elif key in ('model','provider'): fail(q,-32602,'settings `'+key+'` is not writable as given')
  elif key=='reasoning_effort' and p.get('value') is not None and p['value'] not in ('none','minimal','low','medium','high','xhigh','max','ultra'): fail(q,-32602,'not writable')
  else:
   v=values()
   if p.get('value') is None: v.pop(key,None)
   else: v[key]=p['value']
   json.dump(v,open(stored,'w'))
   reply(q,{'keyPath':key,'effectiveValue':p.get('value')})
 elif 'id' in q:reply(q,{})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    /// Held open: session events arrive as notifications, and a dropped inbox
    /// closes the connection under the next one.
    _inbox: RpcInbox,
    session: Value,
}

impl Harness {
    async fn new(environment: &[(&str, &str)], stored: Option<Value>) -> Self {
        Self::started_on(environment, stored, None).await
    }

    /// A conversation started with extra `session.create` fields (the
    /// contributor switch among them).
    async fn started_with(
        environment: &[(&str, &str)],
        stored: Option<Value>,
        extra: Value,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("muse-fixture");
        std::fs::write(&entry, FIXTURE).unwrap();
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(stored) = stored {
            std::fs::write(root.path().join("muse-settings.json"), stored.to_string()).unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", &entry);
        for (name, value) in environment {
            command.env(name, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let mut create = json!({"workspacePath": root.path(), "agent": "muse", "transport": "msp"});
        for (key, value) in extra.as_object().unwrap() {
            create[key] = value.clone();
        }
        let created = tokio::time::timeout(
            Duration::from_secs(10),
            client.call("session.create", create),
        )
        .await
        .expect("agentd answered")
        .expect("the conversation");
        Self {
            session: created["snapshot"]["sessionId"].clone(),
            root,
            child,
            client,
            _inbox: inbox,
        }
    }

    /// A conversation started on `model`, as the start page names one.
    async fn started_on(
        environment: &[(&str, &str)],
        stored: Option<Value>,
        model: Option<&str>,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("muse-fixture");
        std::fs::write(&entry, FIXTURE).unwrap();
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(stored) = stored {
            std::fs::write(root.path().join("muse-settings.json"), stored.to_string()).unwrap();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_MUSE_PATH", &entry);
        for (name, value) in environment {
            command.env(name, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let mut create = json!({"workspacePath": root.path(), "agent": "muse", "transport": "msp"});
        if let Some(model) = model {
            create["model"] = json!(model);
        }
        let created = tokio::time::timeout(
            Duration::from_secs(10),
            client.call("session.create", create),
        )
        .await
        .expect("agentd answered")
        .expect("the conversation");
        Self {
            session: created["snapshot"]["sessionId"].clone(),
            root,
            child,
            client,
            _inbox: inbox,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        tokio::time::timeout(Duration::from_secs(30), self.client.call(method, params))
            .await
            .expect("agentd answered")
            .map_err(|error| error.to_string())
    }

    fn calls(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["method"] == method)
            .collect()
    }

    /// The arguments the conversation's own host was started with.
    fn conversation_host_arguments(&self) -> Value {
        let host = self.calls("session/start")[0]["pid"].clone();
        self.host_arguments(&host)
    }

    fn host_arguments(&self, pid: &Value) -> Value {
        self.calls("#argv")
            .into_iter()
            .find(|call| &call["pid"] == pid)
            .expect("the conversation's host was started")["params"]
            .clone()
    }

    /// The arguments of the host that took the conversation up last.
    fn resumed_host_arguments(&self) -> Value {
        let host = self
            .calls("session/resume")
            .last()
            .expect("the conversation was resumed")["pid"]
            .clone();
        self.host_arguments(&host)
    }

    /// The conversation's model as Synchord shows and keeps it.
    async fn model(&self) -> Value {
        let snapshot = self
            .call("session.snapshot", json!({"sessionId": self.session}))
            .await
            .unwrap();
        snapshot["configOptions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["id"] == "model")
            .expect("the model menu")["currentValue"]
            .clone()
    }

    fn stored(&self) -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(self.root.path().join("muse-settings.json")).unwrap(),
        )
        .unwrap()
    }

    async fn stop(mut self) {
        let _ = self.call("agentd.shutdown", json!({})).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_switches_contributor_mode_in_muses_own_settings() {
    let harness = Harness::new(&[], Some(json!({"contributor_mode_enabled": true}))).await;
    let snapshot = harness
        .call("session.snapshot", json!({"sessionId": harness.session}))
        .await
        .unwrap();
    let settings = snapshot["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "settings")
        .expect("/settings is offered");
    assert_eq!(settings["action"]["type"], "manage_agent_settings");

    let read = harness
        .call(
            "session.agentSettings.read",
            json!({"sessionId": harness.session}),
        )
        .await
        .unwrap();
    assert_eq!(read["contributorMode"], json!(true));
    // The whole 1.4.24 schema is listed beside it (m-settings).
    let keys: Vec<&str> = read["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys.len(), 10, "{keys:?}");
    assert!(keys.contains(&"reasoning_effort") && keys.contains(&"model"));

    let set = harness
        .call(
            "session.agentSettings.set",
            json!({"sessionId": harness.session, "contributorMode": false}),
        )
        .await
        .unwrap();
    assert_eq!(set["contributorMode"], json!(false));
    // Written by Muse, in its own file, and nothing else in it touched.
    assert_eq!(harness.stored(), json!({"contributor_mode_enabled": false}));
    assert_eq!(
        harness.calls("settings/writeValue")[0]["params"],
        json!({"keyPath": "contributor_mode_enabled", "value": false})
    );
    // Asked of a short-lived host with the experimental API, never of the
    // conversation's own host.
    let conversation_host = harness.calls("session/start")[0]["pid"].clone();
    for call in harness.calls("settings/read") {
        assert_ne!(call["pid"], conversation_host);
    }
    assert!(
        harness
            .calls("initialize")
            .iter()
            .any(|call| call["params"]["capabilities"]["experimentalApi"] == true)
    );

    let again = harness
        .call(
            "session.agentSettings.read",
            json!({"sessionId": harness.session}),
        )
        .await
        .unwrap();
    assert_eq!(again["contributorMode"], json!(false));
    harness.stop().await;
}

/// Every schema key Muse offers is read, and the writable ones are written
/// by name (`m-settings`): the default reasoning effort among them. `model`
/// stays listed but Muse refuses the write, and says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_whole_settings_schema_is_read_and_written_by_name() {
    let harness = Harness::new(&[], Some(json!({"contributor_mode_enabled": true}))).await;
    let read = harness
        .call(
            "session.agentSettings.read",
            json!({"sessionId": harness.session}),
        )
        .await
        .unwrap();
    let model = read["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|key| key["key"] == "model")
        .expect("the default model key is listed");
    assert_eq!(model["writable"], json!(false));
    assert!(model["note"].as_str().unwrap().contains("1.4.24"));
    let effort = read["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|key| key["key"] == "reasoning_effort")
        .expect("the default effort key is listed");
    assert_eq!(effort["writable"], json!(true));
    assert!(
        effort["choices"]
            .as_array()
            .unwrap()
            .contains(&json!("minimal"))
    );

    let written = harness
        .call(
            "session.agentSettings.setKey",
            json!({"sessionId": harness.session, "key": "reasoning_effort", "value": "minimal"}),
        )
        .await
        .unwrap();
    assert_eq!(written["values"]["reasoning_effort"], json!("minimal"));
    assert_eq!(harness.stored()["reasoning_effort"], json!("minimal"));
    // Clearing returns the key to Muse's fallback.
    let cleared = harness
        .call(
            "session.agentSettings.setKey",
            json!({"sessionId": harness.session, "key": "reasoning_effort", "value": null}),
        )
        .await
        .unwrap();
    assert!(cleared["values"].get("reasoning_effort").is_none());
    // A key Muse refuses, and one it does not have, both say why.
    let refused = harness
        .call(
            "session.agentSettings.setKey",
            json!({"sessionId": harness.session, "key": "model", "value": "muse-wonder-1.0"}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("not writable"), "{refused}");
    let unknown = harness
        .call(
            "session.agentSettings.setKey",
            json!({"sessionId": harness.session, "key": "nope", "value": 1}),
        )
        .await
        .unwrap_err();
    assert!(unknown.contains("no setting named"), "{unknown}");
    harness.stop().await;
}

/// The menu leads with Muse's newest release, named, though its version
/// number is lower than Spark 1.3's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_newest_muse_model_leads_the_menu_by_its_own_name() {
    let harness = Harness::new(&[], None).await;
    let snapshot = harness
        .call("session.snapshot", json!({"sessionId": harness.session}))
        .await
        .unwrap();
    let model = snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "model")
        .expect("the model menu")
        .clone();
    let choices: Vec<_> = model["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| (choice["value"].clone(), choice["name"].clone()))
        .collect();
    assert_eq!(
        choices[0],
        (json!("muse-wonder-1.0"), json!("Muse Wonder 1.0"))
    );
    assert_eq!(choices[1].0, json!("muse-spark-1.3"));
    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_muse_without_contributor_mode_says_so() {
    let harness = Harness::new(&[("FIXTURE_NO_CONTRIBUTOR", "1")], None).await;
    let read = harness
        .call(
            "session.agentSettings.read",
            json!({"sessionId": harness.session}),
        )
        .await
        .unwrap();
    assert!(read.get("contributorMode").is_none(), "{read}");
    assert_eq!(read["keys"].as_array().unwrap().len(), 9);
    let refused = harness
        .call(
            "session.agentSettings.set",
            json!({"sessionId": harness.session, "contributorMode": true}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("no contributor mode"), "{refused}");
    assert!(harness.calls("settings/writeValue").is_empty());
    harness.stop().await;
}

/// A conversation is the kind it was started as (a
/// plain Muse Wonder ran as its Contributor twin while Muse's own setting was
/// on). From 1.4.8 its host is held to that kind for its life, either way,
/// and the reading says so beside Muse's own setting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_runs_as_the_kind_it_was_started_as_whatever_muse_is_set_to() {
    let on = Some(json!({"contributor_mode_enabled": true}));
    let plain = Harness::started_on(
        &[("FIXTURE_VERSION", "1.4.13")],
        on.clone(),
        Some("muse-wonder-1.0"),
    )
    .await;
    let arguments = plain.conversation_host_arguments();
    let arguments: Vec<&str> = arguments
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        arguments
            .windows(3)
            .any(|words| words == ["serve", "--contributor-mode", "off"]),
        "{arguments:?}"
    );
    assert_eq!(
        plain.calls("session/start")[0]["params"]["modelId"],
        "muse-wonder-1.0"
    );
    let read = plain
        .call(
            "session.agentSettings.read",
            json!({"sessionId": plain.session}),
        )
        .await
        .unwrap();
    assert_eq!(read["contributorMode"], json!(true));
    assert_eq!(read["conversationContributorMode"], json!(false));
    plain.stop().await;

    let twin = Harness::started_on(
        &[("FIXTURE_VERSION", "1.4.13")],
        Some(json!({"contributor_mode_enabled": false})),
        Some("muse-wonder-1.0-contributor"),
    )
    .await;
    let arguments = twin.conversation_host_arguments();
    assert!(
        arguments
            .as_array()
            .unwrap()
            .windows(3)
            .any(|words| words == [json!("serve"), json!("--contributor-mode"), json!("on")]),
        "{arguments}"
    );
    // The host's mode makes the twin; it is told the base model.
    assert_eq!(
        twin.calls("session/start")[0]["params"]["modelId"],
        "muse-wonder-1.0"
    );
    let read = twin
        .call(
            "session.agentSettings.read",
            json!({"sessionId": twin.session}),
        )
        .await
        .unwrap();
    assert_eq!(read["contributorMode"], json!(false));
    assert_eq!(read["conversationContributorMode"], json!(true));
    twin.stop().await;

    // Named no model: Muse's default, as Muse is set.
    let unnamed = Harness::new(&[("FIXTURE_VERSION", "1.4.13")], on).await;
    let arguments = unnamed.conversation_host_arguments().to_string();
    assert!(!arguments.contains("--contributor-mode"), "{arguments}");
    let read = unnamed
        .call(
            "session.agentSettings.read",
            json!({"sessionId": unnamed.session}),
        )
        .await
        .unwrap();
    assert_eq!(read["contributorMode"], json!(true));
    assert!(read.get("conversationContributorMode").is_none());
    unnamed.stop().await;
}

/// Muse names the base model on a contributor host, on `session/start`
/// itself (1.4.24, signed in). The conversation keeps the twin it runs as,
/// so the new host that a change of sandbox or a reopen starts runs it as a
/// contributor one again (both came back with the mode off, and
/// a reopened Contributor conversation ran on the plain model).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_contributor_conversation_stays_one_on_every_new_host() {
    let twin = Harness::started_on(
        &[("FIXTURE_VERSION", "1.4.24")],
        Some(json!({"contributor_mode_enabled": false})),
        Some("muse-wonder-1.0-contributor"),
    )
    .await;
    assert_eq!(twin.model().await, "muse-wonder-1.0-contributor");
    let held_on = |arguments: &Value| {
        arguments
            .as_array()
            .unwrap()
            .windows(3)
            .any(|words| words == [json!("serve"), json!("--contributor-mode"), json!("on")])
    };

    // The sandbox is fixed when a host starts: this change starts another.
    twin.call(
        "session.setConfigOption",
        json!({"sessionId": twin.session, "configId": "permission_mode", "value": "allowAll"}),
    )
    .await
    .unwrap();
    let arguments = twin.resumed_host_arguments();
    assert!(held_on(&arguments), "{arguments}");
    assert_eq!(twin.model().await, "muse-wonder-1.0-contributor");

    // Closed and opened again, as after a restart of the service.
    twin.call("session.close", json!({"sessionId": twin.session}))
        .await
        .unwrap();
    twin.call("session.open", json!({"sessionId": twin.session}))
        .await
        .unwrap();
    let arguments = twin.resumed_host_arguments();
    assert!(held_on(&arguments), "{arguments}");
    assert_eq!(twin.model().await, "muse-wonder-1.0-contributor");
    assert_eq!(twin.calls("session/resume").len(), 2);
    twin.stop().await;
}

/// Contributor is a switch for the conversation, chosen when it starts: a plain model with the switch on runs its host with the
/// mode on and is kept as its twin, exactly as a twin named outright was;
/// an older conversation that names a twin still opens as one (above).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_contributor_switch_starts_a_plain_model_as_its_twin() {
    let switched = Harness::started_with(
        &[("FIXTURE_VERSION", "1.4.24")],
        Some(json!({"contributor_mode_enabled": false})),
        json!({"model": "muse-wonder-1.0", "startChoices": {"contributor": true}}),
    )
    .await;
    let arguments = switched.conversation_host_arguments();
    assert!(
        arguments
            .as_array()
            .unwrap()
            .windows(3)
            .any(|words| words == [json!("serve"), json!("--contributor-mode"), json!("on")]),
        "{arguments}"
    );
    // The host's mode makes the twin; it is told the base model.
    assert_eq!(
        switched.calls("session/start")[0]["params"]["modelId"],
        "muse-wonder-1.0"
    );
    assert_eq!(switched.model().await, "muse-wonder-1.0-contributor");
    let read = switched
        .call(
            "session.agentSettings.read",
            json!({"sessionId": switched.session}),
        )
        .await
        .unwrap();
    assert_eq!(read["conversationContributorMode"], json!(true));
    switched.stop().await;

    // The switch off holds a plain conversation plain, whatever Muse's
    // own setting says.
    let off = Harness::started_with(
        &[("FIXTURE_VERSION", "1.4.24")],
        Some(json!({"contributor_mode_enabled": true})),
        json!({"model": "muse-wonder-1.0", "startChoices": {"contributor": false}}),
    )
    .await;
    let arguments = off.conversation_host_arguments();
    assert!(
        arguments
            .as_array()
            .unwrap()
            .windows(3)
            .any(|words| words == [json!("serve"), json!("--contributor-mode"), json!("off")]),
        "{arguments}"
    );
    assert_eq!(off.model().await, "muse-wonder-1.0");
    off.stop().await;
}
