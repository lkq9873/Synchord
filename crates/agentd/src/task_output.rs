//! On-demand output in the background dock. Paths come only from the owning
//! session's recorded task; reading never starts an Agent or changes its work.
use std::path::Path;
use synchord_protocol::{
    SessionEventKind, SessionId, SessionTask, SessionTaskOutput, ToolDetail, ToolText,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const OUTPUT_LIMIT: usize = 64 * 1024;

pub(crate) async fn read(
    state: &crate::ServerState,
    session_id: &SessionId,
    task_id: &str,
) -> Result<SessionTaskOutput, String> {
    let root = {
        let store = state.durable_store.lock().await;
        if store.session(session_id).is_none() {
            return Err("Conversation not found.".into());
        }
        store.root().to_path_buf()
    };
    let live = state.sessions.lock().await.get(session_id).cloned();
    // A subagent's output is its own conversation, which only its Agent holds.
    if let Some(live) = &live
        && let Some(output) = live.task_output(task_id).await
    {
        return Ok(SessionTaskOutput {
            output: Some(output?),
        });
    }
    let task = if let Some(live) = live {
        live.snapshot()
            .await
            .tasks
            .and_then(|tasks| tasks.items.into_iter().find(|task| task.id == task_id))
    } else {
        recorded_task(&root, session_id, task_id)?
    }
    .ok_or("That task does not belong to this conversation.")?;
    let output = if let Some(path) = task.output_file {
        Some(read_file(Path::new(path.as_str())).await?)
    } else if let (Some(turn), Some(tool)) = (task.origin_turn_id, task.tool_call_id) {
        crate::event_journal::read_turn(&root, session_id, &turn)
            .into_iter()
            .rev()
            .find_map(|event| match event.event {
                SessionEventKind::ToolCall {
                    tool_call_id,
                    detail: Some(detail),
                    ..
                } if tool_call_id == tool => match detail {
                    ToolDetail::Command { output, .. } | ToolDetail::Text { output, .. } => output,
                    ToolDetail::Mcp { result, .. } => result,
                    _ => None,
                },
                _ => None,
            })
    } else {
        None
    };
    Ok(SessionTaskOutput { output })
}

fn recorded_task(
    root: &Path,
    session: &SessionId,
    id: &str,
) -> Result<Option<SessionTask>, String> {
    let mut after = 0;
    let mut tasks = None;
    loop {
        let page = crate::event_journal::EventJournal::read_passive(root, session, after)
            .map_err(|e| e.to_string())?;
        if after == 0 {
            tasks = page.snapshot.as_ref().and_then(|s| s.tasks.clone());
        }
        for event in &page.events {
            if event.seq > page.snapshot_seq
                && let SessionEventKind::TasksChanged { tasks: updated } = &event.event
            {
                tasks = Some(updated.clone());
            }
        }
        if !page.has_more {
            break;
        }
        let next = page.events.last().map_or(after, |e| e.seq);
        if next <= after {
            break;
        }
        after = next;
    }
    Ok(tasks.and_then(|tasks| tasks.items.into_iter().find(|task| task.id == id)))
}

/// Bound I/O as well as the returned text, retaining the beginning and end.
async fn read_file(path: &Path) -> Result<ToolText, String> {
    if !tokio::fs::metadata(path)
        .await
        .map_err(|e| format!("Cannot read task output: {e}"))?
        .is_file()
    {
        return Err("Task output is not a regular file.".into());
    }
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| format!("Cannot read task output: {e}"))?;
    let length = file.metadata().await.map_err(|e| e.to_string())?.len();
    let mut bytes = Vec::new();
    let head = if length > OUTPUT_LIMIT as u64 {
        OUTPUT_LIMIT / 4
    } else {
        OUTPUT_LIMIT
    };
    (&mut file)
        .take(head as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| e.to_string())?;
    if length <= OUTPUT_LIMIT as u64 {
        return Ok(ToolText {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            output_readable: false,
            omitted_bytes: None,
        });
    }
    let start = String::from_utf8_lossy(&bytes).into_owned();
    let tail = OUTPUT_LIMIT - head;
    file.seek(std::io::SeekFrom::Start(length - tail as u64))
        .await
        .map_err(|e| e.to_string())?;
    bytes.clear();
    file.take(tail as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| e.to_string())?;
    Ok(ToolText {
        text: format!("{start}\n…\n{}", String::from_utf8_lossy(&bytes)),
        output_readable: false,
        omitted_bytes: Some(length - head as u64 - bytes.len() as u64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_current_output_and_bounds_large_files_without_losing_the_ending() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("output");
        std::fs::write(&path, "building\n").unwrap();
        assert_eq!(read_file(&path).await.unwrap().text, "building\n");
        std::fs::write(
            &path,
            format!("start{}finished", "x".repeat(OUTPUT_LIMIT * 2)),
        )
        .unwrap();
        let output = read_file(&path).await.unwrap();
        assert!(output.text.starts_with("start"));
        assert!(output.text.ends_with("finished"));
        assert!(output.omitted_bytes.unwrap() > 0);
        assert!(output.text.len() < OUTPUT_LIMIT + 10);
        assert!(read_file(root.path()).await.is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(read_file(&path).await.is_err());
    }
}
