use super::*;

/// A lead's command-shaped briefs belong in the member's model input.
#[tokio::test]
async fn a_brief_that_begins_with_a_bang_does_not_run_as_the_persons_shell_command() {
    let h = Harness::new().await;
    let team = json!({"enabled": true, "minutesPerHead": 30, "worktrees": false, "members": [
        {"agent": "codex", "permissionMode": "read-only"},
        {"agent": "claude"},
        {"agent": "codex"}
    ]});
    let lead = h.create("codex", Some(team)).await.unwrap();
    // The unmatched parenthesis makes these examples inert in a shell.
    let codex_bang = "! ) Review the Codex notes.";
    let claude_bang = "! ) Review the Claude Code notes.";
    let slash = "/status Review the label in the status panel.";
    let turn = h
        .start_turn(
            &lead,
            &delegate(json!([
                {"action":"start","member":"codex-1","title":"Read-only member","brief":codex_bang},
                {"action":"start","member":"claude-1","title":"Claude Code member","brief":claude_bang},
                {"action":"start","member":"codex-2","title":"Status panel reviewer","brief":slash},
                {"action":"wait","mode":"all","timeoutSeconds":8}
            ])),
        )
        .await;
    h.completion(&lead, &turn).await;
    let results = h.results();
    assert_eq!(results.len(), 4, "{results:?}");
    assert!(h.lines("codex-shell.jsonl").is_empty());

    let codex = h.lines("codex-turns.jsonl");
    for brief in [codex_bang, slash] {
        assert!(
            codex.iter().any(|frame| frame["text"]
                .as_str()
                .is_some_and(|text| text.starts_with(brief))),
            "{codex:?}"
        );
    }
    let claude = h.lines("claude-turns.jsonl");
    assert!(
        claude
            .iter()
            .any(|frame| frame["text"].as_str().is_some_and(|text| text
                .starts_with("Forwarded message:\n\n")
                && text.contains(claude_bang))),
        "{claude:?}"
    );
    h.stop().await;
}
