//! Held thinking and the event that follows it are journaled under the one
//! delivery lock: while that lock is held elsewhere, neither a flush nor an
//! event emitted beside the stream may take the held text out of the buffer
//! before it can be journaled, where another event could overtake it.
use std::path::Path;

use super::*;

const NO_CATALOG: &str = "no catalog in this test";

/// A session with a real journal and nowhere to talk to: a child that
/// only sleeps and a desktop whose other end is gone, so journaling is
/// the only effect an event can have.
async fn session_for_test(root: &Path, id: &SessionId) -> ClaudeSession {
    let mut child = crate::process_tree::spawn_child(
        Command::new("sleep")
            .arg("60")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    )
    .unwrap();
    let stdin = child.stdin.take().unwrap();
    let (here, there) = tokio::io::duplex(1024);
    let (reader, writer) = tokio::io::split(here);
    let (desktop, _inbox) = synchord_protocol::connect_rpc(reader, writer);
    drop(there);
    let identity = crate::session::SessionIdentity {
        session_id: id.clone(),
        workspace_root: synchord_protocol::WorkspaceRootId::parse("root-1").unwrap(),
        native_session_id: Some("native-test".to_owned()),
        attached_to: None,
        transport: synchord_protocol::SessionTransport::Native,
        restored_snapshot: None,
        allow_replacement: false,
    };
    let snapshot = crate::session::initial_session_snapshot(
        &identity,
        crate::test_paths::agent_path("workspace"),
        Vec::new(),
        Vec::new(),
        crate::session::SessionCapabilities {
            accepts_image_prompts: false,
            image_input_supported: None,
            file_input_media_types: &[],
            accepts_turn_steering: false,
            rewinds_conversation: false,
            rewinds_files_with_conversation: false,
        },
    );
    ClaudeSession {
        command: Arc::new(std::ffi::OsString::from("sleep")),
        stdin: Arc::new(Mutex::new(stdin)),
        child: Arc::new(Mutex::new(child)),
        pending_controls: Arc::new(Mutex::new(HashMap::new())),
        usage: Arc::new(Mutex::new(usage::UsageObserver::default())),
        native_session_id: "native-test".to_owned().into(),
        agent: AgentImplementation {
            id: AgentKind::Claude,
            name: "Claude Code".to_owned(),
            version: "test".to_owned(),
            protocol_version: 1,
        },
        snapshot: Arc::new(Mutex::new(snapshot)),
        event_delivery: Arc::new(Mutex::new(())),
        approval_delivery: Arc::new(Mutex::new(())),
        pending_approvals: Arc::new(Mutex::new(HashMap::new())),
        cancelled_controls: Arc::new(Mutex::new(HashSet::new())),
        current_turn: Arc::new(Mutex::new(None)),
        turn_model: Arc::default(),
        cancel_requested: Arc::new(Mutex::new(None)),
        steering: Arc::new(Mutex::new(Steering::default())),
        turn_actions: Arc::new(Mutex::new(())),
        config_actions: Arc::default(),
        pending_interactions: Arc::new(Mutex::new(HashSet::new())),
        native_task_ids: Arc::new(Mutex::new(HashSet::new())),
        background_reply: Arc::new(AtomicBool::new(false)),
        background_turn: Arc::new(Mutex::new(None)),
        pending_notification: Arc::new(Mutex::new(None)),
        active_tools: Arc::new(Mutex::new(HashMap::new())),
        tool_inputs: Arc::new(Mutex::new(HashMap::new())),
        saw_text: Arc::new(AtomicBool::new(false)),
        pending_thought: Arc::new(Mutex::new(None)),
        message_break: Arc::new(AtomicBool::new(false)),
        closing: Arc::new(AtomicBool::new(false)),
        desktop,
        inputs: crate::user_input::Inputs::default(),
        models: Arc::new(Mutex::new(Vec::new())),
        skill_catalog: Arc::new(Mutex::new(Err(NO_CATALOG.into()))),
        // A test's own reason, not one the interface translates.
        reported_extensions: Arc::new(Mutex::new(crate::agent_extensions::unavailable(
            synchord_protocol::ExtensionKind::CommandsAndSkills,
            NO_CATALOG,
        ))),
        model: Arc::new(Mutex::new("default".to_owned())),
        effort: Arc::new(Mutex::new(None)),
        ultracode: Arc::new(Mutex::new(false)),
        knows_ultracode: Arc::new(AtomicBool::new(true)),
        fast: Arc::new(Mutex::new(None)),
        permission_mode: Arc::new(Mutex::new("default".to_owned())),
        conversation_choices: Arc::default(),
        plugin_dir: None,
        advisors: Arc::default(),
        advisor: Arc::new(Mutex::new(None)),
        fallback: Arc::new(Mutex::new(None)),
        fallback_started: None,
        knows_compact_window: Arc::new(AtomicBool::new(false)),
        compact_window: Arc::new(Mutex::new(None)),
        goal_record: Arc::new(Mutex::new(goal::GoalRecord::for_session(root, id))),
        flag_settings: Arc::new(Mutex::new(json!({}))),
        event_journal: EventJournal::open(root, id.clone())
            .unwrap()
            .with_file_diffs(),
        desktop_mcp: None,
        desktop_calls: Arc::new(Mutex::new(HashMap::new())),
        team: None,
        side_questions: crate::side_questions::SideQuestions::default(),
        tasks: Arc::new(Mutex::new(plan::Tasks::default())),
        last_prompt: Arc::default(),
        subagents: Arc::new(Mutex::new(subagents::load(root, id, "native-test"))),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_thinking_stays_buffered_until_it_can_be_journaled_before_the_turns_end() {
    let root = tempfile::tempdir().unwrap();
    let id = SessionId::new();
    let session = session_for_test(root.path(), &id).await;
    let turn = TurnId::new();
    session.buffer_thought(turn.clone(), "held thought").await;

    // While delivery is held, a flush from the stream and the turn's
    // end from beside it both wait: the held text is taken only by
    // whoever then journals it, ahead of that turn's end.
    let delivery = session.event_delivery.lock().await;
    let flushing = {
        let session = session.clone();
        tokio::spawn(async move { session.flush_thought().await })
    };
    let ending = {
        let session = session.clone();
        let turn = turn.clone();
        tokio::spawn(async move {
            session
                .emit(
                    Some(turn),
                    SessionEventKind::TurnCompleted {
                        status: TurnStatus::Cancelled,
                        stop_reason: "interrupted".to_owned(),
                    },
                )
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        session.pending_thought.lock().await.is_some(),
        "held thinking was taken out of the buffer before it could be journaled"
    );
    drop(delivery);
    flushing.await.unwrap();
    ending.await.unwrap();

    let read = EventJournal::read_passive_all(root.path(), &id).unwrap();
    let thoughts: Vec<(u64, &str)> = read
        .events
        .iter()
        .filter_map(|event| match &event.event {
            SessionEventKind::AgentThoughtChunk { text } => Some((event.seq, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(thoughts.len(), 1, "{:?}", read.events);
    assert_eq!(thoughts[0].1, "held thought");
    let ended = read
        .events
        .iter()
        .find(|event| matches!(event.event, SessionEventKind::TurnCompleted { .. }))
        .expect("the turn's end is journaled");
    assert!(
        thoughts[0].0 < ended.seq,
        "held thinking at {} landed after the turn's end at {}",
        thoughts[0].0,
        ended.seq
    );
    assert!(session.pending_thought.lock().await.is_none());
}
