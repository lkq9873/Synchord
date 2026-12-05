//! Resident Grok conversations on one process.
//!
//! Measured on 1.0.62 (`1474f9cbdd91`), the acceptance home, 2026-10-17, with
//! no prompt. `_x.ai/sessions/list` with `{}` and with `{sessionId}` both
//! returned every live session. The JSON-RPC result was
//! `{result: {sessions: [...]}}`. A row had `sessionId`, `title` (null),
//! `cwd`, `isWorktree`, `modelId`, `reasoningEffort`, `yolo`, `activity`,
//! `resident`, `lastChangeUnixMs`, and `origin.kind` (`local`). `yolo` is not
//! copied. `_x.ai/session/list` returned no rows. Deleting one session sent
//! `_x.ai/sessions/changed` `{upserted: [], removed: [id]}` with no top-level
//! session id. `session/set_model` changed the listed model and effort and
//! sent no `sessions/changed`. No subagent was spawned, so this list is not
//! evidence about children.

use std::collections::HashSet;

use serde_json::Value;
use synchord_protocol::ResidentSession;

use crate::tool_text::truncate_line;

const ROSTER_KEPT: usize = 64;
const ID_LIMIT: usize = 128;
const TITLE_LIMIT: usize = 240;
const CWD_LIMIT: usize = 512;
const MODEL_LIMIT: usize = 64;
const EFFORT_LIMIT: usize = 32;
const ACTIVITY_LIMIT: usize = 64;
const ORIGIN_LIMIT: usize = 32;

/// Sessions from a list response. `None` when the body has no session array,
/// including a response this parser cannot read. An empty array is a roster.
pub(super) fn from_list(value: &Value) -> Option<Vec<ResidentSession>> {
    let sessions = value
        .get("sessions")
        .and_then(Value::as_array)
        .or_else(|| value.pointer("/result/sessions").and_then(Value::as_array))?;
    Some(collect(sessions))
}

/// Apply one `_x.ai/sessions/changed` to a roster already listed. `None` when
/// the notice has neither `removed` nor `upserted`. An upserted item this
/// parser cannot read is skipped; removals still apply. The upserted item's
/// shape was not observed on 1.0.62, so it is read as a list row.
pub(super) fn apply_change(
    current: &[ResidentSession],
    params: &Value,
) -> Option<Vec<ResidentSession>> {
    let removed = params.get("removed").and_then(Value::as_array);
    let upserted = params.get("upserted").and_then(Value::as_array);
    if removed.is_none() && upserted.is_none() {
        return None;
    }
    let mut sessions = current.to_vec();
    if let Some(removed) = removed {
        let gone: HashSet<&str> = removed.iter().filter_map(Value::as_str).collect();
        sessions.retain(|session| !gone.contains(session.id.as_str()));
    }
    if let Some(upserted) = upserted {
        for item in upserted {
            let Some(row) = row(item) else {
                continue;
            };
            if let Some(existing) = sessions.iter_mut().find(|session| session.id == row.id) {
                *existing = row;
            } else if sessions.len() < ROSTER_KEPT {
                sessions.push(row);
            }
        }
    }
    Some(sessions)
}

fn collect(items: &[Value]) -> Vec<ResidentSession> {
    let mut sessions: Vec<ResidentSession> = Vec::new();
    for item in items {
        let Some(row) = row(item) else {
            continue;
        };
        if let Some(existing) = sessions.iter_mut().find(|session| session.id == row.id) {
            *existing = row;
        } else if sessions.len() < ROSTER_KEPT {
            sessions.push(row);
        }
    }
    sessions
}

fn row(item: &Value) -> Option<ResidentSession> {
    let id = item.get("sessionId").and_then(Value::as_str)?.trim();
    if id.is_empty() || id.chars().any(char::is_control) {
        return None;
    }
    let origin = item
        .pointer("/origin/kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|kind| !kind.is_empty() && !kind.chars().any(char::is_control))
        .map(|kind| truncate_line(kind, ORIGIN_LIMIT));
    Some(ResidentSession {
        id: truncate_line(id, ID_LIMIT),
        title: text(item, "title", TITLE_LIMIT),
        cwd: text(item, "cwd", CWD_LIMIT),
        worktree: item
            .get("isWorktree")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        model: text(item, "modelId", MODEL_LIMIT),
        reasoning_effort: text(item, "reasoningEffort", EFFORT_LIMIT),
        activity: text(item, "activity", ACTIVITY_LIMIT),
        resident: item
            .get("resident")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        changed_at_unix_ms: item.get("lastChangeUnixMs").and_then(Value::as_u64),
        origin,
    })
}

fn text(value: &Value, key: &str, limit: usize) -> Option<String> {
    let text = value.get(key).and_then(Value::as_str)?.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    Some(truncate_line(text, limit))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sample() -> serde_json::Value {
        json!({
            "sessionId": "01a14664-d5a8-7671-8289-760b503e7b45",
            "title": null,
            "cwd": "/tmp/roster",
            "isWorktree": false,
            "modelId": "grok-4.5",
            "reasoningEffort": "low",
            "yolo": true,
            "activity": "idle",
            "resident": true,
            "lastChangeUnixMs": 1792182377729u64,
            "origin": {"kind": "local"}
        })
    }

    #[test]
    fn a_nested_list_and_a_flat_list_read_the_same_row() {
        let nested = from_list(&json!({"result": {"sessions": [sample()]}})).expect("nested");
        let flat = from_list(&json!({"sessions": [sample()]})).expect("flat");
        assert_eq!(nested, flat);
        let row = &nested[0];
        assert_eq!(row.id, "01a14664-d5a8-7671-8289-760b503e7b45");
        assert_eq!(row.title, None);
        assert_eq!(row.cwd.as_deref(), Some("/tmp/roster"));
        assert!(!row.worktree);
        assert_eq!(row.model.as_deref(), Some("grok-4.5"));
        assert_eq!(row.reasoning_effort.as_deref(), Some("low"));
        assert_eq!(row.activity.as_deref(), Some("idle"));
        assert!(row.resident);
        assert_eq!(row.changed_at_unix_ms, Some(1792182377729));
        assert_eq!(row.origin.as_deref(), Some("local"));
        let stored = serde_json::to_value(row).unwrap();
        assert!(stored.get("yolo").is_none());
    }

    #[test]
    fn an_empty_list_is_a_roster_and_a_missing_array_is_not() {
        assert_eq!(
            from_list(&json!({"result": {"sessions": []}})).as_deref(),
            Some([].as_slice())
        );
        assert!(from_list(&json!({"result": {}})).is_none());
        assert!(from_list(&json!({})).is_none());
    }

    #[test]
    fn a_row_without_an_id_is_skipped() {
        let listed = from_list(&json!({"sessions": [
            {"title": "no id"},
            {"sessionId": "ok", "resident": true},
            {"sessionId": "bad\nid"}
        ]}))
        .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "ok");
    }

    #[test]
    fn a_delete_with_an_empty_upsert_removes_the_id() {
        let current = from_list(&json!({"sessions": [
            sample(),
            {"sessionId": "other", "modelId": "grok-4.7", "reasoningEffort": "high", "resident": true}
        ]}))
        .unwrap();
        let next = apply_change(
            &current,
            &json!({"upserted": [], "removed": ["01a14664-d5a8-7671-8289-760b503e7b45"]}),
        )
        .unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].id, "other");
    }

    #[test]
    fn an_unreadable_upsert_still_applies_the_removal() {
        let current = from_list(&json!({"sessions": [sample()]})).unwrap();
        let id = current[0].id.clone();
        let next = apply_change(
            &current,
            &json!({"upserted": [{"not": "a row"}], "removed": [id]}),
        )
        .unwrap();
        assert!(next.is_empty());
        assert!(apply_change(&current, &json!({"note": "no arrays"})).is_none());
    }
}
