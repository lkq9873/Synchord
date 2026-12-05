//! Claude Code names a file for a large Bash result. Copy only a regular
//! output in this native session's tool-results directory, never a client path.
use std::path::{Component, Path};

use super::*;

impl ClaudeSession {
    pub(crate) fn read_tool_output(
        &self,
        tool: &ToolCallId,
        offset: u64,
    ) -> Result<synchord_protocol::ToolOutputPage, String> {
        self.event_journal.tool_outputs().read(tool, offset)
    }

    pub(super) fn retain_tool_output(
        &self,
        event: &mut SessionEventKind,
        reported: Option<&Value>,
    ) {
        let SessionEventKind::ToolCall {
            tool_call_id,
            detail: Some(ToolDetail::Command { output, .. }),
            ..
        } = event
        else {
            return;
        };
        let Some(path) = reported
            .and_then(|value| value.get("persistedOutputPath"))
            .and_then(Value::as_str)
        else {
            return;
        };
        let result = checked_output(Path::new(path), &self.native_session_id).and_then(|path| {
            self.event_journal
                .tool_outputs()
                .copy_file(tool_call_id, &path)
                .map_err(|error| error.to_string())
        });
        match result {
            Ok(()) => {
                let shown = output.get_or_insert_with(|| tool_text::head("", 0));
                shown.output_readable = true;
                if let Some(bytes) = reported
                    .and_then(|value| value.get("persistedOutputSize"))
                    .and_then(Value::as_u64)
                {
                    // Claude's inline view is a preview of its file. Its own
                    // omitted middle adds to anything Synchord shortened.
                    let retained = shown.text.len() as u64;
                    let omitted = bytes.saturating_sub(retained);
                    shown.omitted_bytes = (omitted > 0).then_some(omitted);
                }
            }
            Err(error) => eprintln!("Cannot retain Claude Code command output: {error}"),
        }
    }
}

fn checked_output(path: &Path, native_session: &str) -> Result<std::path::PathBuf, String> {
    let projects = crate::native_history::claude::projects_dir()
        .ok_or("Claude Code projects directory is unavailable")?;
    checked_under(path, &projects, native_session)
}

fn checked_under(
    path: &Path,
    projects: &Path,
    native_session: &str,
) -> Result<std::path::PathBuf, String> {
    let relative = path
        .strip_prefix(projects)
        .map_err(|_| "output is outside Claude Code projects")?;
    let components: Vec<_> = relative.components().collect();
    if components.len() != 4
        || !components
            .iter()
            .all(|part| matches!(part, Component::Normal(_)))
        || components[1].as_os_str() != native_session
        || components[2].as_os_str() != "tool-results"
        || path.extension().is_none_or(|ext| ext != "txt")
    {
        return Err("output is not in this Claude Code session's tool-results".into());
    }
    // Reject symlinks at every level, including a file that points elsewhere.
    let mut current = projects.to_path_buf();
    for part in components {
        current.push(part);
        if crate::path_guard::is_redirect(
            &std::fs::symlink_metadata(&current).map_err(|error| error.to_string())?,
        ) {
            return Err("output path contains a symlink".into());
        }
    }
    if !current.is_file() {
        return Err("output is not a regular file".into());
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_named_sessions_output_directory_can_be_copied() {
        let root = tempfile::tempdir().unwrap();
        let projects = root.path().join("projects");
        let output = projects.join("project/native/tool-results/output.txt");
        std::fs::create_dir_all(output.parent().unwrap()).unwrap();
        std::fs::write(&output, "output").unwrap();
        assert!(checked_under(&output, &projects, "native").is_ok());
        assert!(checked_under(&output, &projects, "other").is_err());
        assert!(
            checked_under(
                &projects.join("project/native/tool-results/../outside.txt"),
                &projects,
                "native"
            )
            .is_err()
        );
        #[cfg(unix)]
        {
            std::fs::remove_file(&output).unwrap();
            std::os::unix::fs::symlink(root.path().join("outside.txt"), &output).unwrap();
            assert!(checked_under(&output, &projects, "native").is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_output_directory_junction_is_not_a_session_owned_output() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let projects = root.path().join("projects");
        let session = projects.join("project/native");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(outside.path().join("output.txt"), "outside").unwrap();
        crate::test_paths::directory_link(outside.path(), &session.join("tool-results"));
        assert!(
            checked_under(
                &session.join("tool-results/output.txt"),
                &projects,
                "native"
            )
            .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(outside.path().join("output.txt")).unwrap(),
            "outside"
        );
    }
}
