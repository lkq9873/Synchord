//! Which reasoning tiers a Muse model offers, through the real adapter and an
//! isolated stdio host. No account or model request is used.
//!
//! The peer answers MSP; the capability source is the catalog file Muse
//! maintains, planted in this test's own `HOME`. Together they cover a catalog
//! that changes, a model the catalog does not describe, and values the host
//! refuses.
#![cfg(unix)]
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path, process::Stdio, time::Duration};
use synchord_protocol::{RpcClient, RpcInbox, connect_rpc};
use tokio::process::{Child, Command};

/// Muse Code 1.3.0's shapes: `session/start` answers under `session` with the
/// model and provider it resolved, `model/list` rows carry no effort field,
/// and both commands ack with `accepted`.
const FIXTURE: &str = r#"#!/usr/bin/python3
import sys,json,os
# Synchord asks for a conversation's title in a Muse host of its own, started
# with --disable-shell (muse_title.rs); this stand-in serves conversations.
if '--disable-shell' in sys.argv: sys.exit(0)
assert os.environ.get('MUSE_NO_AUTO_UPDATE') == '1', 'must not update during discovery or launch'
if '--version' in sys.argv: print(os.environ.get('FIXTURE_VERSION','1.3.0'));sys.exit(0)
native='fixture-session-'+str(os.getpid())
default=os.environ.get('FIXTURE_DEFAULT_MODEL','muse-spark-1.3-contributor')
reject=os.environ.get('FIXTURE_REJECT_EFFORT','')
log=os.environ['HOME']+'/calls.jsonl'
def send(v):print(json.dumps(v),flush=True)
def reply(q,v):send({'jsonrpc':'2.0','id':q['id'],'result':v})
def fail(q,code,message):send({'jsonrpc':'2.0','id':q['id'],'error':{'code':code,'message':message}})
for line in sys.stdin:
 q=json.loads(line);m=q.get('method');p=q.get('params',{})
 open(log,'a').write(json.dumps({'method':m,'params':p})+'\n')
 if m=='initialize':reply(q,{'schema':{'version':1},'serverInfo':{'version':os.environ.get('FIXTURE_VERSION','1.3.0')}})
 elif m=='session/start':
  reply(q,{'session':{'sessionId':native,'modelId':p.get('modelId') or default,'providerId':'meta','approvalMode':{'mode':'promptUnmatched'},'status':'idle'}})
 elif m=='model/list':
  if os.environ.get('FIXTURE_EMPTY_LIST')=='1':
   # Muse Code 1.4.15 measured live: the bundled catalog alone, no rows,
   # on a signed-in host.
   reply(q,{'providerId':'meta','profileId':'tbh','source':'bundledCatalog','models':[]})
  else:
   spark12={'modelId':'muse-spark-1.2'}
   if os.environ.get('FIXTURE_LIST_TIERS')=='1':
    # Muse Code 1.4.7's row shape: the complete set on `variants`, the
    # default beside it, and only the described subset (here none) on
    # `reasoningEffortVariants`.
    spark12={'modelId':'muse-spark-1.2','variants':['minimal','high'],
     'defaultReasoningEffort':'high','reasoningEffortVariants':[]}
   reply(q,{'providerId':'meta','profileId':'tbh','source':'providerCatalog','models':[
     {'modelId':'muse-spark-1.3-contributor'},{'modelId':'muse-spark-1.3'},
     spark12,{'modelId':'muse-spark-9'}]})
 elif m=='session/setReasoningEffort':
  if p.get('reasoningEffort')==reject: fail(q,-32602,'invalid params: reasoningEffort')
  else: reply(q,{'commandId':p['commandId'],'status':'accepted'})
 elif m=='session/setModel':reply(q,{'commandId':p['commandId'],'status':'accepted'})
 elif m=='turn/start':
  reply(q,{'commandId':p['commandId'],'turnId':p['commandId'],'status':'accepted','disposition':'started','startedNewTurn':True})
  send({'jsonrpc':'2.0','method':'turn/completed','params':{'sessionId':native,'turnId':p['commandId'],'terminal':'completed'}})
 elif 'id' in q:reply(q,{})
"#;

/// The installed catalog's shape, reduced to the fields the adapter reads.
/// `max` is reported by the Spark 1.3 pair and not by 1.2; `ultra` is a wire
/// spelling that no row reports.
fn catalog(rows: &str) -> String {
    format!(
        r#"{{"schema_version":1,"provider_id":"meta","profile_id":"tbh","source":"provider_catalog","rows":[{rows}]}}"#
    )
}

fn row(model: &str, tiers: &[&str]) -> String {
    let variants: Vec<String> = tiers
        .iter()
        .map(|tier| format!(r#"{{"tier":"{tier}","description":null}}"#))
        .collect();
    format!(
        r#"{{"model_id":"{model}","provider_id":"meta","visibility":"visible","is_default":false,"reasoning_effort_variants":[{}]}}"#,
        variants.join(",")
    )
}

fn installed_rows() -> String {
    [
        row(
            "muse-spark-1.3",
            &["high", "low", "max", "medium", "minimal", "xhigh"],
        ),
        row(
            "muse-spark-1.3-contributor",
            &["high", "low", "max", "medium", "minimal", "xhigh"],
        ),
        row(
            "muse-spark-1.2",
            &["high", "low", "medium", "minimal", "xhigh"],
        ),
    ]
    .join(",")
}

struct Harness {
    root: tempfile::TempDir,
    child: Child,
    client: RpcClient,
    /// Held open: session events arrive as notifications, and a dropped inbox
    /// closes the connection under the next one.
    _inbox: RpcInbox,
    session: Option<Value>,
}

impl Harness {
    /// A host and an isolated `HOME`. `rows` is `None` for a machine whose
    /// Muse has never written a catalog.
    async fn new(rows: Option<&str>) -> Self {
        Self::with_environment(rows, &[]).await
    }

    async fn with_environment(rows: Option<&str>, environment: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("muse-fixture");
        std::fs::write(&entry, FIXTURE).unwrap();
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(rows) = rows {
            write_catalog(root.path(), rows);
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
        Self {
            root,
            child,
            client,
            _inbox: inbox,
            session: None,
        }
    }

    async fn create(&mut self, extra: Value) -> Result<Value, String> {
        let mut params = json!({
            "workspacePath": self.root.path(),
            "agent": "muse",
            "transport": "msp",
        });
        for (key, value) in extra.as_object().into_iter().flatten() {
            params[key] = value.clone();
        }
        let created = self.call("session.create", params).await?;
        self.session = Some(created["snapshot"]["sessionId"].clone());
        Ok(created)
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        tokio::time::timeout(Duration::from_secs(10), self.client.call(method, params))
            .await
            .expect("agentd answered")
            .map_err(|error| error.to_string())
    }

    async fn set(&self, config_id: &str, value: &str) -> Result<Value, String> {
        self.call(
            "session.setConfigOption",
            json!({
                "sessionId": self.session.clone().expect("a session"),
                "configId": config_id,
                "value": value,
            }),
        )
        .await
    }

    async fn snapshot(&self) -> Value {
        self.call(
            "session.snapshot",
            json!({"sessionId": self.session.clone().expect("a session")}),
        )
        .await
        .expect("the snapshot")
    }

    fn calls(&self) -> Vec<Value> {
        let path = self.root.path().join("calls.jsonl");
        if !path.exists() {
            return Vec::new();
        }
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    async fn stop(mut self) {
        let _ = self.call("agentd.shutdown", json!({})).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

fn write_catalog(home: &Path, rows: &str) {
    let directory = home.join(".local/share/muse/model-catalog");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("6d657461__p746268.json"), catalog(rows)).unwrap();
}

fn model_option(snapshot: &Value) -> Value {
    snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "model")
        .expect("the model control is published")
        .clone()
}

fn effort_option(snapshot: &Value) -> Value {
    snapshot["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["id"] == "reasoning_effort")
        .expect("the reasoning control is published")
        .clone()
}

fn choices(option: &Value) -> Vec<String> {
    option["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| choice["value"].as_str().unwrap().to_owned())
        .collect()
}

/// The reported defect, end to end: the Spark 1.3 pair offers the `max` its
/// catalog row reports, nothing offers the `ultra` no row reports, and the
/// selected value reaches the host spelled exactly as it was chosen.
#[tokio::test]
async fn a_model_offers_the_tiers_its_catalog_row_reports() {
    let mut harness = Harness::new(Some(&installed_rows())).await;
    harness
        .create(json!({"model": "muse-spark-1.3", "reasoningEffort": "max"}))
        .await
        .expect("max is reported for muse-spark-1.3");
    let option = effort_option(&harness.snapshot().await);
    assert_eq!(
        choices(&option),
        ["minimal", "low", "medium", "high", "xhigh", "max"]
    );
    assert_eq!(option["currentValue"], "max");

    let set = harness
        .calls()
        .into_iter()
        .find(|call| call["method"] == "session/setReasoningEffort")
        .expect("the standing default was set");
    assert_eq!(set["params"]["reasoningEffort"], "max");

    harness
        .call(
            "turn.start",
            json!({"sessionId": harness.session.clone().unwrap(), "prompt": "hello"}),
        )
        .await
        .expect("the turn starts");
    let turn = harness
        .calls()
        .into_iter()
        .find(|call| call["method"] == "turn/start")
        .expect("the turn reached the host");
    assert_eq!(turn["params"]["reasoningEffort"], "max");
    harness.stop().await;
}

/// A combination the catalog contradicts never reaches a process, and the
/// refusal names the model and what it does report.
#[tokio::test]
async fn a_tier_the_model_does_not_report_is_refused_before_the_host_starts() {
    let mut harness = Harness::new(Some(&installed_rows())).await;
    let refused = harness
        .create(json!({"model": "muse-spark-1.2", "reasoningEffort": "max"}))
        .await
        .expect_err("muse-spark-1.2 does not report max");
    assert!(refused.contains("muse-spark-1.2"), "{refused}");
    assert!(
        refused.contains("minimal, low, medium, high, xhigh"),
        "{refused}"
    );
    // `ultra` is the other half of the defect: it is a wire spelling, not a
    // tier this model takes, and it is never renamed to the one it does.
    assert!(!refused.contains("ultra"), "{refused}");
    assert!(harness.calls().is_empty(), "the host was started anyway");
    harness.stop().await;
}

/// Switching model must not carry a tier the new model does not report. MSP
/// has no command to take a standing default back, so the switch is refused
/// while the incompatible tier is in effect rather than leaving it applied
/// invisibly -- and nothing is replaced by a neighbouring tier.
#[tokio::test]
async fn switching_model_does_not_keep_an_incompatible_tier() {
    let mut harness = Harness::new(Some(&installed_rows())).await;
    harness
        .create(json!({"model": "muse-spark-1.3", "reasoningEffort": "max"}))
        .await
        .expect("the session starts");
    let refused = harness
        .set("model", "muse-spark-1.2")
        .await
        .expect_err("the switch is refused while max is selected");
    assert!(refused.contains("muse-spark-1.2"), "{refused}");
    assert!(
        !harness
            .calls()
            .iter()
            .any(|call| call["method"] == "session/setModel"),
        "the model moved anyway"
    );
    let snapshot = harness.snapshot().await;
    assert_eq!(effort_option(&snapshot)["currentValue"], "max");

    // Choosing a tier the older model reports makes the switch available, and
    // the menu then follows the model that is actually selected.
    harness.set("reasoning_effort", "high").await.unwrap();
    harness.set("model", "muse-spark-1.2").await.unwrap();
    let option = effort_option(&harness.snapshot().await);
    assert_eq!(
        choices(&option),
        ["minimal", "low", "medium", "high", "xhigh"]
    );
    assert_eq!(option["currentValue"], "high");
    harness.stop().await;
}

/// Muse Code 1.4.7 names each model's tiers on its `model/list` row
/// (`variants`): the session's menu follows the host's row where it names
/// the model, even when Muse's cached catalog says more. The row's
/// `reasoningEffortVariants` (empty here) is not the menu.
#[tokio::test]
async fn a_models_listed_tiers_win_over_its_cached_catalog() {
    let mut harness =
        Harness::with_environment(Some(&installed_rows()), &[("FIXTURE_LIST_TIERS", "1")]).await;
    harness
        .create(json!({"model": "muse-spark-1.2", "reasoningEffort": "minimal"}))
        .await
        .expect("minimal is listed for muse-spark-1.2");
    let option = effort_option(&harness.snapshot().await);
    assert_eq!(choices(&option), ["minimal", "high"]);
    // A tier only the cached catalog reports is refused, naming the list.
    let refused = harness.set("reasoning_effort", "low").await.unwrap_err();
    assert!(refused.contains("minimal, high"), "{refused}");
    harness.stop().await;
}

/// A catalog Muse rewrites is read again by the next session, without any
/// list in Synchord being edited.
#[tokio::test]
async fn a_changed_catalog_changes_the_menu() {
    let mut harness = Harness::new(Some(&installed_rows())).await;
    harness
        .create(json!({"model": "muse-spark-1.3"}))
        .await
        .unwrap();
    assert!(choices(&effort_option(&harness.snapshot().await)).contains(&"max".to_owned()));

    // Muse ships a tier this build has never heard of and drops another.
    write_catalog(
        harness.root.path(),
        &row("muse-spark-1.3", &["low", "high", "beyond"]),
    );
    harness
        .create(json!({"model": "muse-spark-1.3"}))
        .await
        .unwrap();
    let option = effort_option(&harness.snapshot().await);
    // Forwarded unchanged and placed after the tiers the protocol names.
    assert_eq!(choices(&option), ["low", "high", "beyond"]);
    harness
        .set("reasoning_effort", "beyond")
        .await
        .expect("a tier Muse now reports is selectable");
    let sent: Vec<Value> = harness
        .calls()
        .into_iter()
        .filter(|call| call["method"] == "session/setReasoningEffort")
        .collect();
    assert_eq!(
        sent.last().expect("it reached the host")["params"]["reasoningEffort"],
        "beyond"
    );
    harness.stop().await;
}

/// Muse Code 1.4.15 measured live: a signed-in host answers `model/list`
/// from its bundled catalog alone, which carries no rows, so the in-session
/// model menu would offer nothing at all. The cached provider catalog Muse
/// maintains on disk -- the launch menu's source -- names the models
/// instead, a contributor conversation its own kind only, each once.
#[tokio::test]
async fn an_empty_model_list_falls_back_to_the_cached_catalog() {
    let mut harness = Harness::with_environment(
        Some(&installed_rows()),
        &[("FIXTURE_EMPTY_LIST", "1"), ("FIXTURE_VERSION", "1.4.15")],
    )
    .await;
    harness
        .create(json!({"model": "muse-spark-1.3"}))
        .await
        .unwrap();
    assert_eq!(
        choices(&model_option(&harness.snapshot().await)),
        [
            "muse-spark-1.3",
            "muse-spark-1.3-contributor",
            "muse-spark-1.2"
        ]
    );

    harness
        .create(json!({"model": "muse-spark-1.3-contributor"}))
        .await
        .unwrap();
    assert_eq!(
        choices(&model_option(&harness.snapshot().await)),
        ["muse-spark-1.3-contributor"]
    );
    harness.stop().await;
}

/// No catalog, or a model it does not describe, is unknown rather than
/// unsupported: no menu is advertised, the value is forwarded unchanged, and
/// the host's refusal is surfaced instead of being stored as a selection.
#[tokio::test]
async fn an_undescribed_model_forwards_the_value_and_surfaces_the_refusal() {
    let mut harness = Harness::with_environment(None, &[("FIXTURE_REJECT_EFFORT", "ultra")]).await;
    harness
        .create(json!({"model": "muse-spark-9", "reasoningEffort": "xhigh"}))
        .await
        .expect("an undescribed model is not refused here");
    let option = effort_option(&harness.snapshot().await);
    assert!(choices(&option).is_empty(), "a menu was invented");
    assert_eq!(option["currentValue"], "xhigh");
    let description = option["description"].as_str().unwrap();
    assert!(
        description.contains("does not describe this model"),
        "{description}"
    );
    assert!(description.contains("/effort"), "{description}");

    let refused = harness
        .set("reasoning_effort", "ultra")
        .await
        .expect_err("the host refused the tier");
    assert!(refused.contains("ultra"), "{refused}");
    // Refused means not selected. The session still holds what the host took.
    assert_eq!(
        effort_option(&harness.snapshot().await)["currentValue"],
        "xhigh"
    );
    let sent: Vec<Value> = harness
        .calls()
        .into_iter()
        .filter(|call| call["method"] == "session/setReasoningEffort")
        .collect();
    assert_eq!(sent.len(), 2, "the value was forwarded unchanged");
    assert_eq!(sent[1]["params"]["reasoningEffort"], "ultra");
    harness.stop().await;
}

/// A default model does not silently erase an explicitly requested effort.
#[tokio::test]
async fn an_incompatible_effort_for_the_host_default_refuses_startup() {
    let mut harness = Harness::with_environment(
        Some(&installed_rows()),
        &[("FIXTURE_DEFAULT_MODEL", "muse-spark-1.2")],
    )
    .await;
    let error = harness
        .create(json!({"reasoningEffort": "max"}))
        .await
        .unwrap_err();
    assert!(
        error.contains("max") && error.contains("muse-spark-1.2"),
        "{error}"
    );
    assert!(harness.calls().iter().all(
        |call| call["method"] != "session/setReasoningEffort" && call["method"] != "turn/start"
    ));
    harness.stop().await;
}

#[tokio::test]
async fn an_effort_refused_by_the_host_never_becomes_a_usable_launch() {
    let mut harness =
        Harness::with_environment(Some(&installed_rows()), &[("FIXTURE_REJECT_EFFORT", "max")])
            .await;
    let error = harness
        .create(json!({"model": "muse-spark-1.3", "reasoningEffort": "max"}))
        .await
        .unwrap_err();
    assert!(
        error.contains("Muse refused reasoning effort max"),
        "{error}"
    );
    assert!(
        harness
            .calls()
            .iter()
            .all(|call| call["method"] != "turn/start")
    );
    let state = harness.call("state.snapshot", json!({})).await.unwrap();
    assert!(state["sessions"].as_array().unwrap().is_empty());
    harness.stop().await;
}
