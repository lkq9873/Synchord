use super::*;

fn varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while value > 127 {
        out.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    out.push(value as u8);
    out
}

fn number(field: u64, value: u64) -> Vec<u8> {
    [varint(field << 3), varint(value)].concat()
}

fn bytes(field: u64, value: &[u8]) -> Vec<u8> {
    [
        varint(field << 3 | 2),
        varint(value.len() as u64),
        value.to_vec(),
    ]
    .concat()
}

fn step(kind: u64, field: u64, payload: Vec<u8>, metadata: Vec<u8>) -> Vec<u8> {
    [
        number(1, kind),
        number(4, 3),
        bytes(5, &metadata),
        bytes(field, &payload),
    ]
    .concat()
}

#[test]
fn legacy_tools_keep_their_recorded_output_and_pair_with_planner_calls() {
    for (kind, field, payload, name, expected) in [
        (
            21,
            28,
            bytes(21, &bytes(1, b"command output")),
            "run_command",
            "command output",
        ),
        (
            21,
            28,
            bytes(26, &bytes(2, b"truncated output")),
            "run_command",
            "truncated output",
        ),
        (
            8,
            14,
            bytes(4, b"file content"),
            "view_file",
            "file content",
        ),
        (
            7,
            13,
            bytes(3, b"search results"),
            "grep_search",
            "search results",
        ),
        (
            38,
            47,
            bytes(3, b"MCP result"),
            "call_mcp_tool",
            "MCP result",
        ),
    ] {
        let mut transcript = Transcript::default();
        transcript
            .step(
                0,
                14,
                3,
                &step(14, 19, bytes(2, b"Inspect the workspace"), vec![]),
            )
            .unwrap();
        let call = [
            bytes(1, b"call"),
            bytes(2, name.as_bytes()),
            bytes(3, br#"{"CommandLine":"cat notes.txt"}"#),
        ]
        .concat();
        transcript
            .step(1, 15, 3, &step(15, 20, bytes(7, &call), vec![]))
            .unwrap();
        transcript
            .step(2, kind, 3, &step(kind, field, payload, bytes(4, &call)))
            .unwrap();
        transcript
            .step(
                3,
                15,
                3,
                &step(15, 20, [bytes(1, b"Done."), number(12, 2)].concat(), vec![]),
            )
            .unwrap();
        let transcript = transcript.finish().unwrap();
        assert!(transcript.complete);
        let SessionEventKind::ToolCall {
            status: ToolCallStatus::Completed,
            detail: Some(detail),
            ..
        } = &transcript
            .events
            .iter()
            .rev()
            .find(|e| matches!(e.event, SessionEventKind::ToolCall { .. }))
            .unwrap()
            .event
        else {
            panic!("completed tool")
        };
        let output = match detail {
            ToolDetail::Command { output, .. } | ToolDetail::Text { output, .. } => {
                output.as_ref().unwrap()
            }
            _ => panic!("recorded text"),
        };
        assert_eq!(output.text, expected);
    }
}

#[test]
fn redacted_thinking_is_not_displayed_and_errors_have_failed_terminals() {
    let mut transcript = Transcript::default();
    transcript
        .step(0, 14, 3, &step(14, 19, bytes(2, b"Try once"), vec![]))
        .unwrap();
    let planner = [
        bytes(3, b"REDACTED"),
        number(5, 1),
        bytes(16, b"RAW"),
        bytes(14, b"SIGNATURE"),
        number(12, 13),
    ]
    .concat();
    transcript
        .step(1, 15, 3, &step(15, 20, planner, vec![]))
        .unwrap();
    let transcript = transcript.finish().unwrap();
    assert!(transcript.complete);
    assert_eq!(transcript.events.len(), 2);
    assert!(matches!(
        transcript.events[1].event,
        SessionEventKind::TurnCompleted {
            status: TurnStatus::Failed,
            ..
        }
    ));
}

#[test]
fn json_escaping_cannot_create_an_event_the_journal_cannot_store() {
    let mut transcript = Transcript::default();
    transcript
        .step(0, 14, 3, &step(14, 19, bytes(2, b"Show output"), vec![]))
        .unwrap();
    let planner = bytes(1, &vec![0; 200_000]);
    transcript
        .step(1, 15, 3, &step(15, 20, planner, vec![]))
        .unwrap();
    let transcript = transcript.finish().unwrap();
    assert!(transcript.truncated);
    assert!(transcript.events.iter().any(|e| matches!(&e.event, SessionEventKind::AgentMessageChunk { text } if text.starts_with("[Earlier output omitted]"))));
    for event in transcript.events {
        assert!(serde_json::to_vec(&event).unwrap().len() <= 1024 * 1024 - 4096);
    }
}

#[test]
fn generic_agy_tools_and_invalid_or_cleared_statuses_decode_cleanly() {
    let tools = [
        (
            "c1",
            "read_file",
            r#"{"Path":"/ws/a.rs"}"#,
            3,
            ToolKind::Read,
            ToolCallStatus::Completed,
        ),
        (
            "c2",
            "write_file",
            r#"{"Path":"/ws/b.rs"}"#,
            3,
            ToolKind::Edit,
            ToolCallStatus::Completed,
        ),
        (
            "c3",
            "edit_file",
            r#"{"Path":"/ws/b.rs"}"#,
            3,
            ToolKind::Edit,
            ToolCallStatus::Completed,
        ),
        (
            "c4",
            "code_search",
            r#"{"Query":"foo"}"#,
            3,
            ToolKind::Search,
            ToolCallStatus::Completed,
        ),
        (
            "c5",
            "run_workflow",
            r#"{"Description":"WF"}"#,
            3,
            ToolKind::Agent,
            ToolCallStatus::Completed,
        ),
        (
            "c6",
            "bad_tool",
            r"{}",
            4,
            ToolKind::Other,
            ToolCallStatus::Failed,
        ),
        (
            "c7",
            "edit_file",
            r#"{"Path":"/ws/c.rs"}"#,
            5,
            ToolKind::Edit,
            ToolCallStatus::Cancelled,
        ),
    ];
    let mut transcript = Transcript::default();
    transcript
        .step(
            0,
            14,
            3,
            &step(14, 19, bytes(2, b"Use agy 1.5.9 tools"), vec![]),
        )
        .unwrap();
    let calls: Vec<Vec<u8>> = tools
        .iter()
        .map(|(id, name, args, ..)| {
            bytes(
                7,
                &[
                    bytes(1, id.as_bytes()),
                    bytes(2, name.as_bytes()),
                    bytes(3, args.as_bytes()),
                ]
                .concat(),
            )
        })
        .collect();
    transcript
        .step(1, 15, 3, &step(15, 20, calls.concat(), vec![]))
        .unwrap();
    for (offset, (id, name, args, status, ..)) in tools.iter().enumerate() {
        let call = [
            bytes(1, id.as_bytes()),
            bytes(2, name.as_bytes()),
            bytes(3, args.as_bytes()),
        ]
        .concat();
        let mut raw = [
            number(1, 132),
            number(4, *status),
            bytes(5, &bytes(4, &call)),
            bytes(
                140,
                &if *status == 3 {
                    bytes(2, &bytes(1, b"ok"))
                } else {
                    vec![]
                },
            ),
        ]
        .concat();
        if *status == 4 {
            raw.extend(bytes(31, &bytes(2, b"unknown tool: bad_tool")));
        }
        transcript
            .step(2 + offset as i64, 132, *status, &raw)
            .unwrap();
    }
    transcript
        .step(
            9,
            15,
            3,
            &step(
                15,
                20,
                [bytes(1, b"All handled."), number(12, 2)].concat(),
                vec![],
            ),
        )
        .unwrap();
    transcript
        .step(10, 14, 3, &step(14, 19, bytes(2, b"Cleared turn"), vec![]))
        .unwrap();
    transcript
        .step(11, 15, 5, &[number(1, 15), number(4, 5)].concat())
        .unwrap();
    transcript
        .step(12, 14, 3, &step(14, 19, bytes(2, b"Invalid turn"), vec![]))
        .unwrap();
    transcript
        .step(13, 15, 4, &[number(1, 15), number(4, 4)].concat())
        .unwrap();

    let transcript = transcript.finish().unwrap();
    assert!(transcript.complete);
    assert!(!transcript.busy);
    let final_tools: Vec<_> = transcript
        .events
        .iter()
        .filter_map(|e| match &e.event {
            SessionEventKind::ToolCall {
                tool_call_id,
                status,
                kind,
                detail,
                ..
            } if *status != ToolCallStatus::InProgress => {
                Some((tool_call_id.as_str(), status.clone(), *kind, detail))
            }
            _ => None,
        })
        .collect();
    assert_eq!(final_tools.len(), tools.len());
    for (
        (id, .., expected_kind, expected_status),
        (actual_id, actual_status, actual_kind, detail),
    ) in tools.iter().zip(final_tools)
    {
        assert_eq!(actual_id, format!("antigravity-history-tool-{id}"));
        assert_eq!(actual_status, *expected_status);
        assert_eq!(actual_kind, Some(*expected_kind));
        if *id == "c6" {
            let Some(ToolDetail::Text {
                output: Some(out), ..
            }) = detail
            else {
                panic!("expected short_error output on INVALID step, got {detail:?}");
            };
            assert_eq!(out.text, "unknown tool: bad_tool");
        }
    }
    let terminals: Vec<_> = transcript
        .events
        .iter()
        .filter_map(|e| match &e.event {
            SessionEventKind::TurnCompleted { status, .. } => Some(status.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        terminals,
        [
            TurnStatus::Completed,
            TurnStatus::Cancelled,
            TurnStatus::Failed
        ]
    );
}

/// Antigravity's own progress list and focus line, recorded as generic
/// tools: the turn's plan, and no rows of their own.
#[test]
fn the_progress_list_and_focus_line_are_the_turns_plan_not_rows() {
    let mut transcript = Transcript::default();
    transcript
        .step(
            0,
            14,
            3,
            &step(14, 19, bytes(2, b"Count the lines"), vec![]),
        )
        .unwrap();
    let calls = [
        (
            "p1",
            "update_steps",
            r#"{"steps":[{"status":"in_progress","title":"Read a.txt"},{"status":"pending","title":"Reply"}]}"#,
        ),
        ("p2", "update_focus", r#"{"focus":"Reading a.txt"}"#),
        ("r1", "read_file", r#"{"Path":"/ws/a.txt"}"#),
        (
            "p3",
            "update_steps",
            r#"{"steps":[{"status":"done","title":"Read a.txt"},{"status":"skipped","title":"Reply"}]}"#,
        ),
    ];
    let encoded = |(id, name, args): &(&str, &str, &str)| {
        [
            bytes(1, id.as_bytes()),
            bytes(2, name.as_bytes()),
            bytes(3, args.as_bytes()),
        ]
        .concat()
    };
    let planned: Vec<u8> = calls
        .iter()
        .map(|call| bytes(7, &encoded(call)))
        .collect::<Vec<_>>()
        .concat();
    transcript
        .step(1, 15, 3, &step(15, 20, planned, vec![]))
        .unwrap();
    for (offset, call) in calls.iter().enumerate() {
        let raw = [
            number(1, 132),
            number(4, 3),
            bytes(5, &bytes(4, &encoded(call))),
            bytes(140, &bytes(2, &bytes(1, b"OK"))),
        ]
        .concat();
        transcript.step(2 + offset as i64, 132, 3, &raw).unwrap();
    }
    transcript
        .step(
            6,
            15,
            3,
            &step(
                15,
                20,
                [bytes(1, b"Two lines."), number(12, 2)].concat(),
                vec![],
            ),
        )
        .unwrap();
    let transcript = transcript.finish().unwrap();
    assert!(transcript.complete);
    let tools: Vec<_> = transcript
        .events
        .iter()
        .filter_map(|e| match &e.event {
            SessionEventKind::ToolCall { title, .. } => Some(title.clone()),
            _ => None,
        })
        .collect();
    assert!(tools.iter().all(|title| title == "read file"), "{tools:?}");
    let plans: Vec<_> = transcript
        .events
        .iter()
        .filter_map(|e| match &e.event {
            SessionEventKind::PlanUpdated {
                entries,
                explanation,
            } => Some((
                entries
                    .iter()
                    .map(|entry| (entry.content.as_str(), entry.status))
                    .collect::<Vec<_>>(),
                explanation.clone(),
            )),
            _ => None,
        })
        .collect();
    use synchord_protocol::PlanEntryStatus::{Cancelled, Completed, InProgress, Pending};
    assert_eq!(
        plans,
        vec![
            (vec![("Read a.txt", InProgress), ("Reply", Pending)], None),
            (
                vec![("Read a.txt", InProgress), ("Reply", Pending)],
                Some("Reading a.txt".to_owned())
            ),
            (vec![("Read a.txt", Completed), ("Reply", Cancelled)], None),
        ]
    );
    assert!(matches!(
        transcript.events.last().map(|e| &e.event),
        Some(SessionEventKind::TurnCompleted { .. })
    ));
}
