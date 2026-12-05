//! Bounded, opt-in pages over persisted runs; legacy list calls keep their shape.
use super::*;

pub(super) const MAX_LIMIT: u32 = 100;
pub(super) const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn list(state: &ServerState, value: Value) -> Answer {
    let params: ListRunsParams = parse(value)?;
    Ok(json!(state.runs.list(params)?))
}

pub(super) fn select<'a>(
    runs: impl Iterator<Item = &'a CollaborationRun>,
    params: ListRunsParams,
) -> Result<ListRunsResponse, (i32, String)> {
    if params.limit.is_some_and(|n| !(1..=MAX_LIMIT).contains(&n))
        || (params.after_run_id.is_some() && params.limit.is_none())
    {
        return Err((-32602, "A paged run list needs a limit of 1..=100.".into()));
    }
    let mut rows: Vec<_> = runs
        .filter(|r| {
            params
                .workspace_path
                .as_ref()
                .is_none_or(|p| p == &r.workspace_path)
        })
        .collect();
    rows.sort_by(|a, b| {
        (a.created_at_unix_ms, a.run_id.as_str()).cmp(&(b.created_at_unix_ms, b.run_id.as_str()))
    });
    let Some(limit) = params.limit else {
        return Ok(ListRunsResponse {
            runs: rows.into_iter().cloned().collect(),
            next_after_run_id: None,
        });
    };
    let start = match &params.after_run_id {
        Some(id) => {
            rows.iter().position(|r| &r.run_id == id).ok_or((
                -32602,
                "The run-list cursor is not in this result set.".into(),
            ))? + 1
        }
        None => 0,
    };
    let rows = &rows[start..];
    let mut page: Vec<CollaborationRun> = Vec::new();
    let mut runs_bytes = 0;
    for row in rows.iter().take(limit as usize) {
        let bytes = serde_json::to_vec(*row)
            .map_err(|e| fail(e.to_string()))?
            .len();
        let next_bytes = runs_bytes + bytes + usize::from(!page.is_empty());
        let cursor_bytes = if page.len() + 1 < rows.len() {
            b",\"nextAfterRunId\":".len()
                + serde_json::to_vec(&row.run_id)
                    .map_err(|e| fail(e.to_string()))?
                    .len()
        } else {
            0
        };
        if b"{\"runs\":[]}".len() + next_bytes + cursor_bytes > MAX_PAGE_BYTES {
            break;
        }
        runs_bytes = next_bytes;
        page.push((*row).clone());
    }
    if page.is_empty() && !rows.is_empty() {
        return Err(fail("A run exceeds the paged response limit."));
    }
    let next_after_run_id =
        (page.len() < rows.len()).then(|| page.last().expect("nonempty page").run_id.clone());
    Ok(ListRunsResponse {
        runs: page,
        next_after_run_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_paths::absolute;

    fn run(id: &str, workspace: &str, created: u64) -> CollaborationRun {
        serde_json::from_value(json!({"runId":id,"workspacePath":workspace,"task":"Task","status":"completed",
            "members":[],"checkCommand":null,"judge":null,"judgeSessionId":null,"judgeTurnId":null,
            "verdict":null,"adoption":null,"detail":null,"version":9,"createdAtUnixMs":created,"updatedAtUnixMs":created})).unwrap()
    }
    fn params(value: Value) -> ListRunsParams {
        serde_json::from_value(value).unwrap()
    }
    fn ids(response: &ListRunsResponse) -> Vec<&str> {
        response.runs.iter().map(|r| r.run_id.as_str()).collect()
    }

    #[test]
    fn legacy_reads_and_pages_share_a_stable_order_and_workspace_filter() {
        let rows = [
            run("b", &absolute("work"), 7),
            run("a", &absolute("work"), 7),
            run("other", &absolute("other"), 1),
            run("c", &absolute("work"), 8),
        ];
        let all = select(
            rows.iter(),
            params(json!({"workspacePath":absolute("work")})),
        )
        .unwrap();
        assert_eq!(ids(&all), ["a", "b", "c"]);
        assert!(
            serde_json::to_value(&all)
                .unwrap()
                .get("nextAfterRunId")
                .is_none()
        );
        let first = select(
            rows.iter(),
            params(json!({"workspacePath":absolute("work"),"limit":2})),
        )
        .unwrap();
        assert_eq!(ids(&first), ["a", "b"]);
        assert_eq!(first.next_after_run_id.as_ref().unwrap().as_str(), "b");
        let last = select(
            rows.iter(),
            params(json!({"workspacePath":absolute("work"),"limit":2,"afterRunId":"b"})),
        )
        .unwrap();
        assert_eq!(ids(&last), ["c"]);
        assert!(last.next_after_run_id.is_none());
        assert!(last.runs.iter().all(|r| r.version == 9));
    }

    #[test]
    fn invalid_pages_or_a_cursor_outside_the_filter_are_refused() {
        let rows = [run("a", &absolute("work"), 1)];
        for p in [
            json!({"limit":0}),
            json!({"limit":101}),
            json!({"afterRunId":"a"}),
            json!({"limit":1,"afterRunId":"missing"}),
            json!({"workspacePath":absolute("other"),"limit":1,"afterRunId":"a"}),
        ] {
            assert_eq!(select(rows.iter(), params(p)).unwrap_err().0, -32602);
        }
    }

    #[test]
    fn encoded_byte_limits_include_escaping_and_cursor_and_all_records_remain_reachable() {
        let mut rows: Vec<_> = (0..7)
            .map(|i| run(&format!("{i}"), &absolute("work"), 1))
            .collect();
        // Large retained text is deliberately escape-heavy: character/UTF-8
        // counts alone cannot bound the serialized phone response.
        for row in &mut rows {
            row.detail = Some("\u{1}".repeat(220_000));
        }
        let first = select(rows.iter(), params(json!({"limit":100}))).unwrap();
        assert!(serde_json::to_vec(&first).unwrap().len() <= MAX_PAGE_BYTES);
        assert_eq!(first.runs.len(), 6);
        let cursor = first.next_after_run_id.as_ref().unwrap();
        let last = select(
            rows.iter(),
            params(json!({"limit":100,"afterRunId":cursor})),
        )
        .unwrap();
        assert_eq!(ids(&last), ["6"]);
        assert!(last.next_after_run_id.is_none());
        assert_eq!(first.runs.len() + last.runs.len(), rows.len());
    }
}
