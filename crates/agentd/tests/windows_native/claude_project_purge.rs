use super::{Service, call};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use synchord_protocol::{UserSettings, native_path_identity};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

async fn service(root: &Path) -> Service {
    Service::start(
        root,
        "CLAUDE",
        Path::new(env!("CARGO_BIN_EXE_agentd-native-fixture")),
        "claude-purge",
    )
    .await
}

fn workspace(root: &Path, relative: &str) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(&path).unwrap();
    path
}

fn transcript(config: &Path, name: &str, cwd: &str, native: &Uuid) -> PathBuf {
    let project = config.join("projects").join(name);
    fs::create_dir_all(&project).unwrap();
    let path = project.join(format!("{native}.jsonl"));
    let record = json!({"type":"user","cwd":cwd,"sessionId":native,"message":{"role":"user","content":"hello"}});
    fs::write(&path, format!("{record}\n")).unwrap();
    path
}

fn plan(config: &Path, transcripts: &[&Path]) {
    let directories: Vec<_> = transcripts
        .iter()
        .map(|path| path.parent().unwrap())
        .collect();
    fs::write(
        config.join("test-purge-plan.json"),
        serde_json::to_vec(&directories).unwrap(),
    )
    .unwrap();
}

async fn preview(service: &Service, workspace: &Path) -> Result<Value, String> {
    call(
        &service.client,
        "agent.claudePurge.preview",
        json!({"workspacePath": workspace}),
    )
    .await
}

async fn run(service: &Service, workspace: &Path, preview: &Value) -> Result<Value, String> {
    call(
        &service.client,
        "agent.claudePurge.run",
        json!({"workspacePath": workspace,
        "confirmed": true, "confirmation": preview["confirmation"]}),
    )
    .await
}

#[tokio::test]
async fn claude_purge_requires_a_windows_register_and_checks_the_process_creation_time() {
    let temp = tempfile::tempdir().unwrap();
    let root = native_path_identity(&temp.path().canonicalize().unwrap());
    let project = workspace(&root, "Windows project space");
    let neighbor = workspace(&root, "Windows project space extra");
    let config = root.join("claude-config");
    let native = Uuid::new_v4();
    // A different drive-letter case and slashes still name this exact folder.
    let project_text = project.to_str().unwrap();
    let cwd = project_text[..1].to_ascii_lowercase() + &project_text[1..].replace('\\', "/");
    let record = transcript(&config, "project", &cwd, &native);
    let other = transcript(
        &config,
        "neighbor",
        neighbor.to_str().unwrap(),
        &Uuid::new_v4(),
    );
    let saved = fs::read(&record).unwrap();
    let saved_other = fs::read(&other).unwrap();
    plan(&config, &[&record]);

    let mut service = service(&root).await;
    let preview = preview(&service, &project).await.unwrap();
    assert!(
        preview["text"]
            .as_str()
            .unwrap()
            .contains("Dry run: 1 item(s)")
    );
    assert_eq!(fs::read(&record).unwrap(), saved);
    let unread = run(&service, &project, &preview).await.unwrap_err();
    assert!(
        unread.contains("register of open conversations"),
        "{unread}"
    );
    assert_eq!(fs::read(&record).unwrap(), saved);

    // The test process is alive outside agentd, as a CLI in a terminal would be.
    let pid = std::process::id();
    let start = synchord_platform::process_start_time(pid).unwrap().unwrap();
    let register = config.join("sessions");
    fs::create_dir(&register).unwrap();
    let entry = register.join(format!("{pid}.json"));
    let write_register = |time: u64| {
        fs::write(
            &entry,
            json!({"pid":pid,"sessionId":native,"procStart":time.to_string(),
            "pidDomain":"win32:test-host","entrypoint":"cli"})
            .to_string(),
        )
        .unwrap();
    };
    write_register(start);
    let busy = run(&service, &project, &preview).await.unwrap_err();
    assert!(
        busy.contains(&format!("open in a terminal (process {pid})")),
        "{busy}"
    );
    assert_eq!(fs::read(&record).unwrap(), saved);

    // Leaving the same PID with an old creation time models reuse of a PID.
    write_register(start - 1);
    let purged = run(&service, &project, &preview).await.unwrap();
    assert!(purged["text"].as_str().unwrap().contains("Purged 1 item"));
    assert!(!record.exists());
    assert_eq!(fs::read(&other).unwrap(), saved_other);
    service.stop().await;
}

#[tokio::test]
async fn windows_claude_purge_keeps_moved_and_nested_transcripts() {
    let temp = tempfile::tempdir().unwrap();
    let root = native_path_identity(&temp.path().canonicalize().unwrap());
    let original = workspace(&root, "Original folder");
    let moved_to = workspace(&root, "New folder");
    let nested = workspace(&original, "Child project");
    let config = root.join("claude-config");
    let native = Uuid::new_v4();
    let record = transcript(&config, "original", original.to_str().unwrap(), &native);
    let child = transcript(&config, "child", nested.to_str().unwrap(), &Uuid::new_v4());
    let saved = fs::read(&record).unwrap();
    let saved_child = fs::read(&child).unwrap();

    // The durable index is how agentd knows where a closed conversation now runs.
    let state = workspace(&root, "state");
    let session = Uuid::new_v4();
    fs::write(state.join("state.json"), json!({
        "schemaVersion": 1, "settings": UserSettings::default(),
        "projects": [{"workspaceRoot":"moved-project","workspacePath":moved_to,"lastOpenedAtUnixMs":1}],
        "sessions": [{"sessionId":session,"workspaceRoot":"moved-project","workspacePath":moved_to,
            "agent":"claude","agentVersion":"2.1.329","nativeSessionId":native,"transport":"native",
            "title":"Moved conversation","createdAtUnixMs":1,"updatedAtUnixMs":1}]
    }).to_string()).unwrap();
    let mut service = service(&root).await;
    plan(&config, &[&record]);
    let moved = preview(&service, &original).await.unwrap_err();
    assert!(
        moved.contains(&format!(
            "\"Moved conversation\" ({session}) in {}",
            moved_to.display()
        )),
        "{moved}"
    );
    assert_eq!(fs::read(&record).unwrap(), saved);

    plan(&config, &[&record, &child]);
    let subfolder = preview(&service, &original).await.unwrap_err();
    assert!(
        subfolder.contains("Purge each of those folders first"),
        "{subfolder}"
    );
    assert!(subfolder.contains(nested.to_str().unwrap()), "{subfolder}");
    assert_eq!(fs::read(&record).unwrap(), saved);
    assert_eq!(fs::read(&child).unwrap(), saved_child);
    service.stop().await;
}

async fn wait_for(path: PathBuf) {
    timeout(Duration::from_secs(6), async {
        while !path.is_file() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{} was never written", path.display()));
}

#[tokio::test]
async fn windows_claude_purge_and_reopen_are_serialized() {
    let temp = tempfile::tempdir().unwrap();
    let root = native_path_identity(&temp.path().canonicalize().unwrap());
    let project = workspace(&root, "Project");
    let config = root.join("claude-config");
    fs::create_dir_all(config.join("sessions")).unwrap();
    let mut service = service(&root).await;
    let created = call(
        &service.client,
        "session.create",
        json!({"agent":"claude","transport":"native","workspacePath":project}),
    )
    .await
    .unwrap();
    let session = &created["snapshot"]["sessionId"];
    let session_params = json!({"sessionId":session});
    let turn = call(
        &service.client,
        "turn.start",
        json!({"sessionId":session,"prompt":"Keep this conversation"}),
    )
    .await
    .unwrap();
    timeout(Duration::from_secs(6), async {
        loop {
            let snapshot = call(&service.client, "session.snapshot", session_params.clone())
                .await
                .unwrap();
            if snapshot["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["turnId"] == turn["turnId"] && row["status"] == "completed")
            {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the initial turn completes");
    let close = || call(&service.client, "session.close", session_params.clone());
    close().await.unwrap();
    let durable: Value =
        serde_json::from_slice(&fs::read(root.join("state/state.json")).unwrap()).unwrap();
    let native = durable["sessions"][0]["nativeSessionId"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let record = transcript(&config, "project", project.to_str().unwrap(), &native);
    let saved = fs::read(&record).unwrap();
    plan(&config, &[&record]);
    let confirmation = preview(&service, &project).await.unwrap();
    let open = || call(&service.client, "session.open", session_params.clone());

    // The resuming CLI already read the record, but has not answered initialize.
    // The empty native register leaves only the service's launch reservation.
    fs::write(config.join("hold-resume"), "").unwrap();
    let purge_while_opening = async {
        wait_for(config.join("resume-held")).await;
        let result = run(&service, &project, &confirmation).await;
        fs::write(config.join("release-resume"), "").unwrap();
        result
    };
    let (resumed, refused) = tokio::join!(open(), purge_while_opening);
    assert_eq!(resumed.unwrap()["nativeResumed"], true);
    assert!(
        refused
            .unwrap_err()
            .contains("Close Claude Code conversations in this project")
    );
    assert_eq!(fs::read(&record).unwrap(), saved);
    close().await.unwrap();

    // The reverse ordering: --yes has started with the lifecycle lock held.
    // A new opener cannot even start its native process until the purge ends.
    fs::remove_file(config.join("resume-started")).unwrap();
    fs::write(config.join("hold-purge"), "").unwrap();
    let reopen_while_purging = async {
        wait_for(config.join("purge-held")).await;
        let opening = open();
        tokio::pin!(opening);
        let early = timeout(Duration::from_millis(500), &mut opening).await;
        let launched = config.join("resume-started").exists();
        fs::write(config.join("release-purge"), "").unwrap();
        assert!(early.is_err() && !launched, "open bypassed the purge");
        opening.await
    };
    let (purged, reopened) =
        tokio::join!(run(&service, &project, &confirmation), reopen_while_purging);
    assert!(
        purged.unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("Purged 1 item")
    );
    // The purge took its native record: the conversation reopens read-only and says so.
    let reopened = reopened.unwrap();
    let reason = reopened["unavailableReason"].as_str().unwrap_or_default();
    assert!(reason.contains("was purged"), "{reopened}");
    assert!(!record.exists());
    let durable_after: Value =
        serde_json::from_slice(&fs::read(root.join("state/state.json")).unwrap()).unwrap();
    assert_eq!(
        durable_after["sessions"][0]["nativeSessionId"],
        json!(native)
    );
    service.stop().await;
}
