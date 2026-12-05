//! Native Claude Code effort and Ultracode: Ultracode offered where the model
//! has `xhigh`, a switch at any effort (2.1.329's `ultracode` setting), both
//! changed mid-conversation through the control channel and shown as what
//! Claude reports in effect rather than what was asked for. The dynamic
//! workflows Ultracode starts arrive as background tasks that name themselves.
//!
//! The production native adapter over stdio, against an isolated stand-in
//! `claude` that keeps the effort state the real CLI keeps (2.1.329, measured
//! on 2026-11-22 with no model call; `FIXTURE_LEGACY` the older one, which
//! knows Ultracode only as an effort). No vendor login, model invocation or
//! subscription usage is involved.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, connect_rpc};
use tokio::{
    process::{Child, Command},
    time::timeout,
};

const CLAUDE: &str = r#"#!/usr/bin/python3
import sys,json,os
legacy=os.environ.get('FIXTURE_LEGACY')=='1'
if '--version' in sys.argv:
    print(('2.1.280' if legacy else '2.1.329')+' (Claude Code)');sys.exit(0)
home=os.environ['HOME']
def log(kind,value):open(home+'/calls.jsonl','a').write(json.dumps({'kind':kind,'value':value})+'\n')
def arg(name):return sys.argv[sys.argv.index(name)+1] if name in sys.argv else None
# on: workflows on by default; off: off by default, as on Pro, until the
# session's flag layer enables them; blocked: an organization policy.
workflows=os.environ.get('FIXTURE_WORKFLOWS','on')
default_on=workflows=='on'
enabled=default_on
models=[{'value':'default','displayName':'Opus','supportedEffortLevels':['low','medium','high','xhigh','max']},
        {'value':'haiku','displayName':'Haiku','supportedEffortLevels':['low','high']}]
model=arg('--model') or 'default'
def runnable():
    levels=next(m for m in models if m['value']==model)['supportedEffortLevels']
    return enabled and workflows!='blocked' and 'xhigh' in levels
effort=None
asked=False      # 2.1.329: the `ultracode` setting, in effect where it can run
legacy_on=False  # 2.1.280: Ultracode as an effort, xhigh plus workflows
def level(value):
    # An effort level as `apply_flag_settings` or `--effort` gives it.
    global effort,asked,legacy_on
    new='xhigh' if value=='ultracode' else value
    changed=new!=effort
    effort=new
    if legacy:legacy_on=value=='ultracode' and runnable()
    elif value=='ultracode':asked=True
    elif changed:asked=False
def flags(settings):
    global enabled,asked
    if 'enableWorkflows' in settings:
        enabled=default_on if settings['enableWorkflows'] is None else settings['enableWorkflows'] is True
    if legacy or 'ultracode' not in settings:
        if 'effortLevel' in settings:level(settings['effortLevel'])
    else:
        if 'effortLevel' in settings:
            global effort
            effort='xhigh' if settings['effortLevel']=='ultracode' else settings['effortLevel']
        asked=settings['ultracode'] is True
def ultracode():return legacy_on if legacy else asked and runnable()
# Claude's own settings can start every session in Ultracode.
if os.environ.get('FIXTURE_SETTINGS_ULTRACODE')=='1':
    enabled=True
    if legacy:legacy_on=True;effort='xhigh'
    else:asked=True
if arg('--effort'):level(arg('--effort'))
launch_settings=json.loads(arg('--settings')) if arg('--settings') else {}
flags(launch_settings)
# A new process has the native default again unless --effort is supplied.
if '--resume' in sys.argv:
    if effort is None:level('medium')
    if os.environ.get('FIXTURE_RESUME_CAP'):level(os.environ['FIXTURE_RESUME_CAP'])
log('launch',{'effort':arg('--effort'),'settings':launch_settings,'resume':arg('--resume'),'session':arg('--session-id')})
def send(v):print(json.dumps(v),flush=True)
def control(rid,resp):send({'type':'control_response','response':{'subtype':'success','request_id':rid,'response':resp}})
# Fast mode: an SDK session reports it off until its flag layer opts in.
# absent: an older CLI reports nothing; ignore: the CLI does not apply it.
fast_fixture=os.environ.get('FIXTURE_FAST','on')
fast=False
for line in sys.stdin:
    try:q=json.loads(line)
    except:continue
    if q.get('type')=='control_request':
        rid=q.get('request_id');req=q.get('request',{});sub=req.get('subtype')
        if sub in('initialize','list_models'):
            reply={'models':models}
            if sub=='initialize' and fast_fixture!='absent':
                reply.update({'fast_mode_state':'off','fast_mode_disabled_reason':'sdk_opt_in_required'})
            control(rid,reply)
        elif sub=='get_settings':
            applied={'model':model,'effort':effort or 'high','ultracode':ultracode()}
            if not legacy:applied.update({'ultracodeRequested':asked,'ultracodeAvailable':runnable()})
            control(rid,{'effective':{'fastMode':fast},'sources':[],'applied':applied})
        elif sub=='apply_flag_settings':
            settings=req.get('settings',{})
            log('settings',settings)
            flags(settings)
            if 'fastMode' in settings and fast_fixture!='ignore':fast=settings['fastMode']
            control(rid,{})
        elif sub=='set_model':
            model=req.get('model');control(rid,{})
        else:control(rid,{})
    elif q.get('type')=='user':
        log('origin',q.get('origin'))
        if 'workflow' in json.dumps(q.get('message',{})):
            send({'type':'system','subtype':'task_started','task_id':'wf-1','description':'Audit every route','task_type':'local_workflow','workflow_name':'audit-routes','is_backgrounded':True})
            send({'type':'system','subtype':'task_progress','task_id':'wf-1','description':'Audit every route','usage':{'total_tokens':52000,'tool_uses':31,'duration_ms':90000}})
        send({'type':'result','subtype':'success','result':'done','is_error':False,'stop_reason':'completed'})
"#;

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
}

impl Harness {
    async fn new(env: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let claude = root.path().join("claude");
        std::fs::write(&claude, CLAUDE).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_agentd"));
        command
            .arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("SYNCHORD_STATE_DIR", root.path().join("state"))
            .env("SYNCHORD_CLAUDE_PATH", &claude);
        for (key, value) in env {
            command.env(key, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let (client, mut inbox) =
            connect_rpc(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        tokio::spawn(async move { while inbox.recv().await.is_some() {} });
        Self {
            root,
            child,
            client,
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        timeout(Duration::from_secs(10), self.client.call(method, params))
            .await
            .unwrap()
            .map_err(|error| error.to_string())
    }

    async fn create(&self, extra: Value) -> Value {
        self.try_create(extra).await.unwrap()
    }

    async fn try_create(&self, extra: Value) -> Result<Value, String> {
        let mut params =
            json!({"workspacePath":self.root.path(),"agent":"claude","transport":"native"});
        for (key, value) in extra.as_object().unwrap() {
            params[key] = value.clone();
        }
        self.call("session.create", params).await
    }

    async fn set_effort(&self, session_id: &Value, value: &str) -> Result<Value, String> {
        self.set(session_id, "reasoning_effort", value).await
    }

    async fn set(&self, session_id: &Value, config: &str, value: &str) -> Result<Value, String> {
        self.call(
            "session.setConfigOption",
            json!({"sessionId":session_id,"configId":config,"value":value}),
        )
        .await
    }

    fn calls(&self, kind: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["kind"] == kind)
            .map(|call| call["value"].clone())
            .collect()
    }

    async fn stop(mut self) {
        let _ = self.client.call("agentd.shutdown", json!({})).await;
        let _ = timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

fn effort_option(options: &Value) -> Value {
    options
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "reasoning_effort")
        .cloned()
        .unwrap()
}

/// What the effort and the Ultracode switch show.
fn shown(options: &Value) -> (Value, Value) {
    let switch = options
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "ultracode")
        .map(|option| option["currentValue"].clone())
        .unwrap_or(Value::Null);
    (effort_option(options)["currentValue"].clone(), switch)
}

fn choices(option: &Value) -> Vec<String> {
    option["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| choice["value"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn ultracode_is_offered_where_the_model_has_xhigh() {
    let harness = Harness::new(&[]).await;
    let opus = harness.create(json!({})).await;
    let options = &opus["snapshot"]["configOptions"];
    let option = effort_option(options);
    assert_eq!(
        choices(&option),
        ["low", "medium", "high", "xhigh", "max", "default"]
    );
    assert_eq!(option["changeBehavior"], "live");
    // Beside the efforts, not among them.
    assert_eq!(shown(options), (json!("default"), json!("off")));
    let haiku = harness.create(json!({"model":"haiku"})).await;
    let options = &haiku["snapshot"]["configOptions"];
    assert_eq!(choices(&effort_option(options)), ["low", "high", "default"]);
    assert_eq!(shown(options).1, Value::Null);
    // Discovery marks the models that can run it among their efforts, as before.
    let listed = harness.call("agent.list", json!({})).await.unwrap();
    let claude = listed["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["id"] == "claude")
        .cloned()
        .unwrap();
    let per_model = claude["modelReasoningEfforts"].as_array().unwrap();
    let efforts = |model: &str| {
        per_model
            .iter()
            .find(|row| row["model"] == model)
            .map(|row| row["efforts"].clone())
            .unwrap()
    };
    assert_eq!(
        efforts("default"),
        json!(["low", "medium", "high", "xhigh", "max", "ultracode"])
    );
    assert_eq!(efforts("haiku"), json!(["low", "high"]));
    harness.stop().await;
}

#[tokio::test]
async fn effort_changes_mid_conversation_and_shows_what_claude_applied() {
    let harness = Harness::new(&[]).await;
    let created = harness.create(json!({})).await;
    let session_id = created["snapshot"]["sessionId"].clone();
    assert_eq!(
        effort_option(&created["snapshot"]["configOptions"])["currentValue"],
        "default"
    );
    for (asked, shown) in [("max", "max"), ("default", "default")] {
        let changed = harness.set_effort(&session_id, asked).await.unwrap();
        assert_eq!(
            effort_option(&changed["configOptions"])["currentValue"],
            shown,
            "{changed}"
        );
    }
    assert_eq!(
        harness.calls("settings"),
        [json!({"effortLevel":"max"}), json!({"effortLevel":null})]
    );
    harness.stop().await;
}

/// On Pro, dynamic workflows default off. Ultracode on is choosing them, so
/// they are turned on in the session's own flag layer; off gives them back to
/// the plan's default. The effort is changed beside it and keeps it.
#[tokio::test]
async fn ultracode_is_a_switch_at_any_effort() {
    let harness = Harness::new(&[("FIXTURE_WORKFLOWS", "off")]).await;
    let created = harness.create(json!({"reasoningEffort":"low"})).await;
    let id = created["snapshot"]["sessionId"].clone();
    let on = harness.set(&id, "ultracode", "on").await.unwrap();
    assert_eq!(shown(&on["configOptions"]), (json!("low"), json!("on")));
    let high = harness.set_effort(&id, "high").await.unwrap();
    assert_eq!(shown(&high["configOptions"]), (json!("high"), json!("on")));
    let off = harness.set(&id, "ultracode", "off").await.unwrap();
    assert_eq!(shown(&off["configOptions"]), (json!("high"), json!("off")));
    assert_eq!(
        harness.calls("settings"),
        [
            json!({"ultracode":true,"enableWorkflows":true}),
            json!({"ultracode":true,"enableWorkflows":true,"effortLevel":"high"}),
            json!({"ultracode":false,"enableWorkflows":null,"effortLevel":"high"}),
        ]
    );
    // `/effort ultracode`, or a client from before the switch: xhigh with it on.
    let legacy_ask = harness.set_effort(&id, "ultracode").await.unwrap();
    assert_eq!(
        shown(&legacy_ask["configOptions"]),
        (json!("xhigh"), json!("on"))
    );
    harness.stop().await;
}

#[tokio::test]
async fn reopening_keeps_the_latest_effort_and_ultracode_on_the_same_native_conversation() {
    let harness = Harness::new(&[("FIXTURE_WORKFLOWS", "off")]).await;
    let created = harness.create(json!({"reasoningEffort":"medium"})).await;
    let id = created["snapshot"]["sessionId"].clone();
    let native_id = harness.calls("launch").last().unwrap()["session"].clone();
    let reopen = || async {
        harness
            .call("session.close", json!({"sessionId":id}))
            .await
            .unwrap();
        let reopened = harness
            .call("session.open", json!({"sessionId":id}))
            .await
            .unwrap();
        assert_eq!(reopened["snapshot"]["sessionId"], id);
        assert_eq!(reopened["nativeResumed"], true);
        assert_eq!(harness.calls("launch").last().unwrap()["resume"], native_id);
        reopened
    };
    for effort in ["high", "low"] {
        harness.set_effort(&id, effort).await.unwrap();
        let reopened = reopen().await;
        assert_eq!(
            shown(&reopened["snapshot"]["configOptions"]),
            (json!(effort), json!("off")),
            "{reopened}"
        );
    }
    harness.set(&id, "ultracode", "on").await.unwrap();
    let reopened = reopen().await;
    assert_eq!(
        shown(&reopened["snapshot"]["configOptions"]),
        (json!("low"), json!("on"))
    );
    // The resumed process starts in it, its workflows on for it alone.
    let launch = harness.calls("launch").last().unwrap().clone();
    assert_eq!(launch["effort"], "low");
    assert_eq!(
        launch["settings"],
        json!({"ultracode":true,"enableWorkflows":true})
    );
    harness.stop().await;
}

#[tokio::test]
async fn initial_effort_is_saved_even_when_closed_before_any_turn_or_configuration_change() {
    let harness = Harness::new(&[]).await;
    let created = harness.create(json!({"reasoningEffort":"high"})).await;
    let id = created["snapshot"]["sessionId"].clone();
    harness
        .call("session.close", json!({"sessionId":id}))
        .await
        .unwrap();
    let reopened = harness
        .call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(reopened["nativeResumed"], true);
    assert_eq!(
        effort_option(&reopened["snapshot"]["configOptions"])["currentValue"],
        "high"
    );
    harness.stop().await;
}

#[tokio::test]
async fn a_reopened_default_effort_stays_native_instead_of_forcing_the_old_level() {
    let harness = Harness::new(&[]).await;
    let created = harness.create(json!({"reasoningEffort":"high"})).await;
    let id = created["snapshot"]["sessionId"].clone();
    harness.set_effort(&id, "default").await.unwrap();
    harness
        .call("session.close", json!({"sessionId":id}))
        .await
        .unwrap();
    let reopened = harness
        .call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(reopened["nativeResumed"], true);
    assert_eq!(
        effort_option(&reopened["snapshot"]["configOptions"])["currentValue"],
        "default"
    );
    assert!(harness.calls("launch").last().unwrap()["effort"].is_null());
    harness.stop().await;
}

#[tokio::test]
async fn reopened_effort_shows_the_new_native_cap_instead_of_the_requested_level() {
    let harness = Harness::new(&[("FIXTURE_RESUME_CAP", "low")]).await;
    let created = harness.create(json!({"reasoningEffort":"high"})).await;
    let id = created["snapshot"]["sessionId"].clone();
    harness
        .call("session.close", json!({"sessionId":id}))
        .await
        .unwrap();
    let reopened = harness
        .call("session.open", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(reopened["nativeResumed"], true);
    assert_eq!(
        effort_option(&reopened["snapshot"]["configOptions"])["currentValue"],
        "low"
    );
    harness.stop().await;
}

/// A new conversation can start in Ultracode at any effort, the start page's
/// switch; a client from before the switch asks for it as the effort.
#[tokio::test]
async fn a_new_conversation_can_start_in_ultracode() {
    let harness = Harness::new(&[("FIXTURE_WORKFLOWS", "off")]).await;
    let created = harness
        .create(json!({"reasoningEffort":"max","startChoices":{"ultracode":true}}))
        .await;
    assert_eq!(
        shown(&created["snapshot"]["configOptions"]),
        (json!("max"), json!("on"))
    );
    let launch = harness.calls("launch").last().unwrap().clone();
    assert_eq!(launch["effort"], "max");
    assert_eq!(
        launch["settings"],
        json!({"ultracode":true,"enableWorkflows":true})
    );
    let older = harness.create(json!({"reasoningEffort":"ultracode"})).await;
    assert_eq!(
        shown(&older["snapshot"]["configOptions"]),
        (json!("xhigh"), json!("on"))
    );
    assert_eq!(harness.calls("launch").last().unwrap()["effort"], "xhigh");
    // Nothing else is patched: it started in it.
    assert!(harness.calls("settings").is_empty());
    harness.stop().await;
}

#[tokio::test]
async fn a_new_conversation_in_ultracode_that_cannot_run_fails_with_the_reason() {
    let harness = Harness::new(&[("FIXTURE_WORKFLOWS", "blocked")]).await;
    for asked in [
        json!({"startChoices":{"ultracode":true}}),
        json!({"reasoningEffort":"ultracode"}),
    ] {
        let refused = harness.try_create(asked).await.unwrap_err();
        assert!(refused.contains("Ultracode is not available"), "{refused}");
    }
    harness.stop().await;
}

#[tokio::test]
async fn ultracode_where_it_cannot_run_is_refused_and_left_off() {
    let harness = Harness::new(&[("FIXTURE_WORKFLOWS", "blocked")]).await;
    let created = harness.create(json!({"reasoningEffort":"high"})).await;
    let session_id = created["snapshot"]["sessionId"].clone();
    let refused = harness
        .set(&session_id, "ultracode", "on")
        .await
        .unwrap_err();
    assert!(refused.contains("Ultracode is not available"), "{refused}");
    assert_eq!(
        harness.calls("settings"),
        [
            json!({"ultracode":true,"enableWorkflows":true}),
            json!({"ultracode":false,"enableWorkflows":null}),
        ]
    );
    let snapshot = harness
        .call("session.snapshot", json!({"sessionId":session_id}))
        .await
        .unwrap();
    assert_eq!(
        shown(&snapshot["configOptions"]),
        (json!("high"), json!("off"))
    );
    harness.stop().await;
}

#[tokio::test]
async fn a_session_claude_starts_in_ultracode_shows_it() {
    // Claude's own `ultracode` setting starts every session with it on.
    let harness = Harness::new(&[("FIXTURE_SETTINGS_ULTRACODE", "1")]).await;
    let created = harness.create(json!({})).await;
    assert_eq!(shown(&created["snapshot"]["configOptions"]).1, json!("on"));
    harness.stop().await;
}

/// An older Claude Code knows Ultracode only as an effort: the switch gives
/// it xhigh with workflows on, and off the level it had.
#[tokio::test]
async fn an_older_claude_code_gets_ultracode_as_its_effort() {
    let harness = Harness::new(&[("FIXTURE_WORKFLOWS", "off"), ("FIXTURE_LEGACY", "1")]).await;
    let created = harness.create(json!({"reasoningEffort":"high"})).await;
    let id = created["snapshot"]["sessionId"].clone();
    let on = harness.set(&id, "ultracode", "on").await.unwrap();
    assert_eq!(shown(&on["configOptions"]), (json!("xhigh"), json!("on")));
    let off = harness.set(&id, "ultracode", "off").await.unwrap();
    assert_eq!(shown(&off["configOptions"]), (json!("xhigh"), json!("off")));
    assert_eq!(
        harness.calls("settings"),
        [
            json!({"enableWorkflows":true,"effortLevel":"ultracode"}),
            json!({"enableWorkflows":null,"effortLevel":"xhigh"}),
        ]
    );
    harness.stop().await;
}

#[tokio::test]
async fn prompts_are_stamped_as_the_users_own() {
    let harness = Harness::new(&[]).await;
    let created = harness.create(json!({})).await;
    let session_id = created["snapshot"]["sessionId"].clone();
    harness
        .call(
            "turn.start",
            json!({"sessionId":session_id,"prompt":"ultracode: audit the routes"}),
        )
        .await
        .unwrap();
    let origins = timeout(Duration::from_secs(10), async {
        loop {
            let origins = harness.calls("origin");
            if !origins.is_empty() {
                return origins;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(origins, [json!({"kind":"human"})]);
    harness.stop().await;
}

#[tokio::test]
async fn a_dynamic_workflow_shows_as_a_named_workflow_task() {
    let harness = Harness::new(&[]).await;
    let created = harness.create(json!({})).await;
    let session_id = created["snapshot"]["sessionId"].clone();
    harness
        .call(
            "turn.start",
            json!({"sessionId":session_id,"prompt":"use a workflow to audit the routes"}),
        )
        .await
        .unwrap();
    let task = timeout(Duration::from_secs(10), async {
        loop {
            let snapshot = harness
                .call("session.snapshot", json!({"sessionId":session_id}))
                .await
                .unwrap();
            if let Some(task) = snapshot["tasks"]["items"]
                .as_array()
                .and_then(|items| items.iter().find(|task| task["id"] == "wf-1"))
                && !task["usage"].is_null()
            {
                return task.clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(task["kind"], "local_workflow");
    assert_eq!(task["workflowName"], "audit-routes");
    assert_eq!(task["description"], "Audit every route");
    assert_eq!(task["usage"]["tokens"], 52000);
    harness.stop().await;
}

fn option(options: &Value, id: &str) -> Option<Value> {
    options
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == id)
        .cloned()
}

#[tokio::test]
async fn fast_mode_opts_the_sdk_in_and_shows_what_took_effect() {
    let harness = Harness::new(&[]).await;
    let created = harness.create(json!({})).await;
    let session = created["snapshot"]["sessionId"].clone();
    let fast = option(&created["snapshot"]["configOptions"], "fast_mode").unwrap();
    assert_eq!(fast["currentValue"], "off");
    // The SDK opt-in is Synchord's to give, so it is not shown as a block.
    assert!(
        !fast["description"]
            .as_str()
            .unwrap()
            .contains("unavailable")
    );
    let changed = harness
        .call(
            "session.setConfigOption",
            json!({"sessionId":session,"configId":"fast_mode","value":"on"}),
        )
        .await
        .unwrap();
    assert_eq!(
        option(&changed["configOptions"], "fast_mode").unwrap()["currentValue"],
        "on"
    );
    assert!(
        harness
            .calls("settings")
            .iter()
            .any(|settings| settings == &json!({"fastMode": true}))
    );
    harness.stop().await;

    // A change the CLI does not apply is refused, not shown as on.
    let ignoring = Harness::new(&[("FIXTURE_FAST", "ignore")]).await;
    let created = ignoring.create(json!({})).await;
    let error = ignoring
        .call(
            "session.setConfigOption",
            json!({"sessionId":created["snapshot"]["sessionId"],"configId":"fast_mode","value":"on"}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("did not apply"), "{error}");
    ignoring.stop().await;

    // A CLI that reports no fast mode gets no control for it.
    let older = Harness::new(&[("FIXTURE_FAST", "absent")]).await;
    let created = older.create(json!({})).await;
    assert!(option(&created["snapshot"]["configOptions"], "fast_mode").is_none());
    older.stop().await;
}
