//! Preview and confirm the native CLI's purge of one explicit project.
//! Validate its targets independently before handing it a destructive flag.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::Value;
use synchord_protocol::{
    AgentKind, AgentPath, ClaudePurgeConversation, ClaudePurgeParams, ClaudePurgePreview,
    ClaudePurgeRun, RpcClient, RpcRequest, RunClaudePurgeParams, native_path_identity,
};

use crate::{
    ServerState, claude_cli,
    native_history::{claude, origin},
    path_guard,
    session::SessionHandle,
};

const CONFIRM: &str =
    "Review the Claude Code project purge preview and confirm before deleting local data.";
const STALE: &str =
    "The Claude Code project purge preview changed. Preview it again before deleting local data.";
const UNSCOPED: &str = "Claude Code's purge plan could not be limited to the specified project.";
const ACTIVE: &str =
    "Close Claude Code conversations in this project before purging its local data.";
const UNCHECKED: &str = "Synchord could not read Claude Code's register of open conversations, so it cannot tell whether another Claude Code has this project open. Purge was refused; no local data was deleted.";
const SUBFOLDERS: &str = "Claude Code would also purge what was done in this folder's subfolders, and Synchord purges one folder at a time";
const MOVED: &str = "Claude Code keeps the records of conversations that moved to another folder under the folder they began in, so purging this folder would delete them";
static PURGE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn handle_request(
    client: &RpcClient,
    state: &ServerState,
    request: RpcRequest,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match dispatch(state, &request.method, request.params).await {
        Ok(value) => client.respond_success(request.id, value).await?,
        Err(message) => client.respond_error(request.id, -32602, message).await?,
    }
    Ok(true)
}

async fn dispatch(state: &ServerState, method: &str, params: Value) -> Result<Value, String> {
    let result = if method == "agent.claudePurge.preview" {
        let params: ClaudePurgeParams =
            serde_json::from_value(params).map_err(|error| error.to_string())?;
        let workspace = project(&params.workspace_path)?;
        let plan = preview(workspace.clone()).await?;
        let affected = affected(state, &workspace, &plan).await?;
        let mut wire = plan.wire;
        wire.confirmation = confirmation(&wire, &affected);
        wire.conversations = affected.into_iter().map(|one| one.wire).collect();
        serde_json::to_value(wire)
    } else {
        let params: RunClaudePurgeParams =
            serde_json::from_value(params).map_err(|error| error.to_string())?;
        if !params.confirmed {
            return Err(CONFIRM.into());
        }
        let _guard = PURGE.lock().await;
        // No conversation opens or closes until the CLI has purged.
        let _lifecycle = state.session_lifecycle.lock().await;
        let workspace = project(&params.workspace_path)?;
        let plan = preview(workspace.clone()).await?;
        let affected = affected(state, &workspace, &plan).await?;
        if confirmation(&plan.wire, &affected) != params.confirmation {
            return Err(STALE.into());
        }
        ensure_closed(state, &workspace, &plan).await?;
        claude::pending_fork_refusal_for(state, plan.sessions.keys().cloned().collect()).await?;
        // Before the CLI deletes: a conversation whose native record goes is
        // read-only from now on, never resumed or replaced by a new one.
        let marked = mark_purged(state, &affected).await?;
        let output = native(&workspace, "--yes", Duration::from_secs(120))
            .await
            .and_then(|output| {
                if output.text.lines().any(|line| {
                    line.starts_with("Purged ")
                        && line.ends_with(&format!(" for {}.", workspace.display()))
                }) {
                    Ok(output)
                } else {
                    Err("Claude Code did not report that this project's purge completed.".into())
                }
            });
        if output.is_err() {
            // What is still there goes on as before.
            unmark_kept(state, marked).await;
        }
        let output = output?;
        serde_json::to_value(ClaudePurgeRun {
            text: output.text,
            warning: output.warning,
        })
    };
    result.map_err(|error| error.to_string())
}

/// A Synchord conversation whose native record is in the plan.
struct Affected {
    wire: ClaudePurgeConversation,
    native: String,
}

/// The CLI's plan, and which of Synchord's conversations lose their native
/// record to it.
fn confirmation(wire: &ClaudePurgePreview, affected: &[Affected]) -> String {
    let ids = affected
        .iter()
        .map(|one| one.wire.session_id.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    claude_cli::fingerprint(&[&wire.confirmation, &ids])
}

async fn mark_purged(state: &ServerState, affected: &[Affected]) -> Result<Vec<Affected>, String> {
    let root = state.durable_store.lock().await.root().to_path_buf();
    let mut marked = Vec::new();
    for one in affected {
        match origin::mark_purged(&root, &one.wire.session_id) {
            Ok(true) => marked.push(Affected {
                wire: one.wire.clone(),
                native: one.native.clone(),
            }),
            Ok(false) => {}
            Err(error) => {
                unmark_kept(state, marked).await;
                return Err(format!(
                    "Synchord could not mark its conversation {} read-only before the purge: {error}. No local data was deleted.",
                    one.wire.session_id
                ));
            }
        }
    }
    Ok(marked)
}

async fn unmark_kept(state: &ServerState, marked: Vec<Affected>) {
    let root = state.durable_store.lock().await.root().to_path_buf();
    let _ = tokio::task::spawn_blocking(move || {
        for one in marked {
            if claude::transcript_path(&one.native).is_some()
                && let Err(error) = origin::unmark_purged(&root, &one.wire.session_id)
            {
                eprintln!(
                    "agentd: could not take back the purge mark of {}: {error}",
                    one.wire.session_id
                );
            }
        }
    })
    .await;
}

/// The folder, as Claude Code names it. One no longer on disk is purged as
/// well -- its subfolder may be what a purge of its parent is refused for --
/// and the CLI (2.1.329) takes such a path literally: it is resolved here
/// through the part of it that is still there.
fn project(path: &AgentPath) -> Result<PathBuf, String> {
    let path = Path::new(path.as_str());
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err("Choose one absolute project folder for Claude Code purge.".into());
    }
    let resolve = |path: &Path| {
        path.canonicalize()
            .map_err(|error| format!("Could not resolve the Claude Code project folder: {error}"))
    };
    if path.is_dir() {
        return resolve(path).map(|path| native_path_identity(&path));
    }
    if std::fs::symlink_metadata(path).is_ok() {
        return Err(format!(
            "{} is not a folder; choose the project folder for Claude Code purge.",
            path.display()
        ));
    }
    let there = path
        .ancestors()
        .skip(1)
        .find(|parent| parent.is_dir())
        .ok_or("Choose one absolute project folder for Claude Code purge.")?;
    let gone = path.strip_prefix(there).map_err(|_| UNSCOPED)?;
    resolve(there).map(|there| native_path_identity(&there.join(gone)))
}

async fn native(
    workspace: &Path,
    option: &str,
    limit: Duration,
) -> Result<claude_cli::LocalOutput, String> {
    let exact = workspace.to_str().ok_or(UNSCOPED)?;
    // A folder no longer there runs it from what is left of its path.
    let dir = workspace
        .ancestors()
        .find(|dir| dir.is_dir())
        .ok_or(UNSCOPED)?;
    claude_cli::output(dir, &["purge", option, "--", exact], limit).await
}

struct Plan {
    wire: ClaudePurgePreview,
    config: PathBuf,
    sessions: BTreeMap<String, String>,
}

async fn preview(workspace: PathBuf) -> Result<Plan, String> {
    let output = native(&workspace, "--dry-run", Duration::from_secs(45)).await?;
    let config =
        claude::config_dir().ok_or("Claude Code's configuration folder could not be found.")?;
    let config = native_path_identity(&config);
    tokio::task::spawn_blocking(move || inspect(&workspace, &config, output))
        .await
        .map_err(|error| error.to_string())?
}

fn inspect(
    workspace: &Path,
    config: &Path,
    output: claude_cli::LocalOutput,
) -> Result<Plan, String> {
    let workspace_text = workspace.to_str().ok_or(UNSCOPED)?;
    let text = output.text.trim();
    if text.lines().next() != Some(format!("Purge plan for {workspace_text}:").as_str()) {
        return Err(UNSCOPED.into());
    }
    let count: usize = text
        .lines()
        .last()
        .and_then(|line| line.strip_prefix("Dry run: "))
        .and_then(|line| line.split_once(' '))
        .and_then(|(count, _)| count.parse().ok())
        .filter(|count| *count > 0)
        .ok_or(UNSCOPED)?;
    let targets: Vec<_> = text
        .lines()
        .filter_map(|line| {
            let (kind, target) = line.trim().split_once(':')?;
            matches!(kind, "dir" | "file" | "filter" | "config").then_some((kind, target.trim()))
        })
        .collect();
    if targets.len() != count {
        return Err(UNSCOPED.into());
    }

    let projects = config.join("projects");
    let project_dirs: Vec<_> = targets
        .iter()
        .filter_map(|(kind, path)| {
            let path = native_path_identity(Path::new(path));
            (*kind == "dir" && path.parent() == Some(projects.as_path())).then_some(path)
        })
        .collect();
    if project_dirs.len() > 1 {
        // The CLI counts a subfolder's sessions in. They are another
        // folder's, which can be another project here.
        let subfolders = project_dirs
            .iter()
            .filter_map(|dir| claude::purge_directory_folders(dir).ok())
            .flatten()
            .filter(|folder| !path_guard::same_folder(workspace, folder))
            .filter(|folder| path_guard::contains_folder(workspace, folder))
            .collect::<BTreeSet<_>>();
        return Err(subfolder_refusal(&subfolders).unwrap_or_else(|| UNSCOPED.into()));
    }
    let project_dir = project_dirs.into_iter().next();
    let sessions = project_dir
        .as_deref()
        .map(|dir| claude::inspect_purge_directory(dir, workspace))
        .transpose()?
        .unwrap_or_default();
    for (kind, target) in targets {
        if kind == "config" {
            let path = target
                .strip_prefix("projects[")
                .and_then(|rest| rest.strip_suffix(']'))
                .and_then(|quoted| serde_json::from_str::<String>(quoted).ok())
                .ok_or(UNSCOPED)?;
            if native_path_identity(Path::new(&path)) != workspace {
                return Err(UNSCOPED.into());
            }
            continue;
        }
        let path = native_path_identity(Path::new(target));
        if kind == "dir" && project_dir.as_ref() == Some(&path) {
            continue;
        }
        let scope = path.strip_prefix(config).map_err(|_| UNSCOPED)?;
        match kind {
            "filter" if scope == Path::new("history.jsonl") => {
                claude::inspect_purge_target(&path)?;
                typed_here(&path, workspace, typed_count(text).ok_or(UNSCOPED)?)?;
            }
            "dir"
                if matching_session(
                    scope,
                    &["tasks", "file-history", "session-env"],
                    false,
                    &sessions,
                ) => {}
            "file" if matching_session(scope, &["debug"], true, &sessions) => {}
            _ => return Err(UNSCOPED.into()),
        }
        claude::inspect_purge_target(&path)?;
    }
    let session_markers = serde_json::to_string(&sessions).map_err(|error| error.to_string())?;
    let confirmation = claude_cli::fingerprint(&[
        workspace_text,
        &config.to_string_lossy(),
        text,
        output.warning.as_deref().unwrap_or_default(),
        &session_markers,
    ]);
    let workspace_path =
        AgentPath::new(workspace_text.to_owned()).map_err(|error| error.to_string())?;
    Ok(Plan {
        wire: ClaudePurgePreview {
            workspace_path,
            text: text.to_owned(),
            confirmation,
            warning: output.warning,
            conversations: Vec::new(),
            session_count: Some(sessions.len() as u64),
        },
        config: config.to_owned(),
        sessions,
    })
}

/// The count the plan gives for its `history.jsonl` filter.
fn typed_count(text: &str) -> Option<usize> {
    let mut lines = text.lines().map(str::trim);
    lines.find(|line| line.starts_with("filter:"))?;
    let (count, rest) = lines.next()?.split_once(' ')?;
    (rest == "prompt(s) typed in this project")
        .then(|| count.parse().ok())
        .flatten()
}

/// The CLI's filter takes the prompts typed in the folder's subfolders as
/// well. Hold it to this folder alone: its rows must be exactly the count.
fn typed_here(history: &Path, workspace: &Path, count: usize) -> Result<(), String> {
    #[derive(serde::Deserialize)]
    struct Row {
        project: Option<String>,
    }
    let file = std::fs::File::open(history).map_err(|error| error.to_string())?;
    let mut projects: BTreeMap<String, usize> = BTreeMap::new();
    for line in std::io::BufRead::lines(std::io::BufReader::new(file)) {
        let line = line.map_err(|error| error.to_string())?;
        if let Some(project) = serde_json::from_str::<Row>(&line)
            .ok()
            .and_then(|row| row.project)
        {
            *projects.entry(project).or_default() += 1;
        }
    }
    let mut here = 0;
    let mut subfolders = BTreeSet::new();
    for (project, rows) in projects {
        let folder = Path::new(&project);
        if path_guard::same_folder(workspace, folder) {
            here += rows;
        } else if path_guard::contains_folder(workspace, folder) {
            subfolders.insert(native_path_identity(folder));
        }
    }
    if let Some(refusal) = subfolder_refusal(&subfolders) {
        return Err(refusal);
    }
    if here != count {
        return Err(UNSCOPED.into());
    }
    Ok(())
}

fn subfolder_refusal(subfolders: &BTreeSet<PathBuf>) -> Option<String> {
    (!subfolders.is_empty()).then(|| {
        let names = subfolders
            .iter()
            .map(|folder| folder.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{SUBFOLDERS} ({names}). Purge each of those folders first, then this one. No local data was deleted."
        )
    })
}

fn matching_session(
    path: &Path,
    folders: &[&str],
    text_file: bool,
    sessions: &BTreeMap<String, String>,
) -> bool {
    if !path
        .parent()
        .and_then(Path::to_str)
        .is_some_and(|dir| folders.contains(&dir))
    {
        return false;
    }
    let id = path.file_name().and_then(|name| name.to_str());
    let id = if text_file {
        id.and_then(|name| name.strip_suffix(".txt"))
    } else {
        id
    };
    id.is_some_and(|id| sessions.contains_key(id))
}

/// Claude Code files a transcript under the folder its conversation began
/// in and keeps appending there after `/cd` or a move into a worktree. The
/// plan names what began here; Synchord's own records say where each
/// conversation is now. A conversation that has left must not lose its
/// transcript to a purge of the folder it left; one still here does, and is
/// named before it is confirmed.
async fn affected(
    state: &ServerState,
    workspace: &Path,
    plan: &Plan,
) -> Result<Vec<Affected>, String> {
    let found: Vec<(Affected, PathBuf)> = {
        let store = state.durable_store.lock().await;
        store
            .sessions_for(AgentKind::Claude)
            .into_iter()
            .filter(|(_, _, native)| plan.sessions.contains_key(native))
            .filter_map(|(id, title, native)| {
                let session = store.session(&id)?;
                Some((
                    Affected {
                        wire: ClaudePurgeConversation {
                            session_id: id,
                            title,
                            workspace_path: session.workspace_path.clone(),
                        },
                        native,
                    },
                    PathBuf::from(session.workspace_path.as_str()),
                ))
            })
            .collect()
    };
    let workspace = workspace.to_owned();
    let (here, moved): (Vec<_>, Vec<_>) = tokio::task::spawn_blocking(move || {
        found
            .into_iter()
            .partition(|(_, now)| path_guard::same_folder(&workspace, now))
    })
    .await
    .map_err(|error| error.to_string())?;
    if moved.is_empty() {
        let mut here: Vec<_> = here.into_iter().map(|(one, _)| one).collect();
        here.sort_by_key(|one| one.wire.session_id.to_string());
        return Ok(here);
    }
    let blockers = moved
        .into_iter()
        .map(|(one, now)| {
            let title = one.wire.title.trim();
            let id = one.wire.session_id.to_string();
            let name = if title.is_empty() {
                id
            } else {
                format!("\"{title}\" ({id})")
            };
            format!("{name} in {}", now.display())
        })
        .collect::<Vec<_>>();
    Err(format!(
        "{MOVED} ({}). Move them back to this folder or delete them first. No local data was deleted.",
        blockers.join(", ")
    ))
}

async fn ensure_closed(state: &ServerState, workspace: &Path, plan: &Plan) -> Result<(), String> {
    let sessions: Vec<_> = state
        .sessions
        .lock()
        .await
        .values()
        .filter(|handle| matches!(handle, SessionHandle::Claude(_)))
        .cloned()
        .collect();
    for session in sessions {
        if plan.sessions.contains_key(&session.native_session_id()) {
            return Err(ACTIVE.into());
        }
        let live = session.snapshot().await;
        let path = Path::new(live.workspace_path.as_str());
        let resolved = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        if native_path_identity(&resolved) == workspace {
            return Err(ACTIVE.into());
        }
    }
    // Opens reserve a launch, then release lifecycle while the CLI starts.
    let launching = state.launching.lock().await.clone();
    let opening = {
        let store = state.durable_store.lock().await;
        launching.keys().any(|id| {
            store.session(id).is_some_and(|session| {
                session.agent == AgentKind::Claude
                    && (plan.sessions.contains_key(&session.native_session_id)
                        || path_guard::same_folder(
                            workspace,
                            Path::new(session.workspace_path.as_str()),
                        ))
            })
        })
    };
    if opening {
        return Err(ACTIVE.into());
    }
    // Another Claude Code -- a terminal, an editor, the desktop app -- keeps
    // writing a conversation it holds, and the CLI's purge does not mind it.
    let Some(holders) = claude::live_holders(&plan.config) else {
        return Err(UNCHECKED.into());
    };
    if let Some(holder) = plan.sessions.keys().find_map(|id| holders.get(id)) {
        return Err(format!("{ACTIVE} {}", holder.said()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_cross_workspace_and_unidentified_purge_targets() {
        let root = tempfile::tempdir().unwrap();
        let root = native_path_identity(&root.path().canonicalize().unwrap());
        let config = root.join("claude");
        let workspace = root.join("work-a");
        let other = root.join("work/a");
        let projects = config.join("projects/project-key");
        std::fs::create_dir_all(&projects).unwrap();
        let plan = || claude_cli::LocalOutput {
            text: format!(
                "Purge plan for {}:\n\n  dir: {}\n\nDry run: 1 item(s) would be deleted.\n",
                workspace.display(),
                projects.display()
            ),
            warning: None,
        };
        let ours = "550e8400-e29b-41d4-a716-446655440000";
        let theirs = "550e8400-e29b-41d4-a716-446655440001";
        let record = |cwd: &Path, id: &str| {
            std::fs::write(
                projects.join(format!("{id}.jsonl")),
                json!({"cwd": cwd,"sessionId":id}).to_string(),
            )
            .unwrap()
        };
        assert!(inspect(&workspace, &config, plan()).is_err());
        record(&workspace, ours);
        let first = inspect(&workspace, &config, plan()).unwrap().wire;
        assert_eq!(first.session_count, Some(1));
        record(&workspace, theirs);
        // A subagent's transcript is part of its conversation, not another.
        let subagents = projects.join(ours).join("subagents");
        std::fs::create_dir_all(&subagents).unwrap();
        std::fs::write(subagents.join("agent-1.jsonl"), "{}").unwrap();
        let second = inspect(&workspace, &config, plan()).unwrap().wire;
        assert_ne!(second.confirmation, first.confirmation);
        assert_eq!(second.session_count, Some(2));
        record(&other, theirs);
        assert!(
            inspect(&workspace, &config, plan())
                .err()
                .unwrap()
                .contains("another workspace")
        );
    }

    /// The real CLI (2.1.329, isolated HOME) counts the
    /// prompts typed in the folder's subfolders into its `history.jsonl`
    /// filter -- "N prompt(s) typed in this project" -- and removes them,
    /// while it leaves a subfolder's own entry in `.claude.json` alone. A
    /// subfolder is another folder, and can be another project here. Only
    /// the file's name is checked, so the plan passes as this folder's alone.
    #[test]
    fn a_history_filter_that_takes_a_subfolders_prompts_is_not_this_folders_alone() {
        let root = tempfile::tempdir().unwrap();
        let root = native_path_identity(&root.path().canonicalize().unwrap());
        let config = root.join("claude");
        let workspace = root.join("work");
        let project = config.join("projects/project-key");
        std::fs::create_dir_all(&project).unwrap();
        let id = "550e8400-e29b-41d4-a716-446655440000";
        std::fs::write(
            project.join(format!("{id}.jsonl")),
            json!({"cwd": workspace, "sessionId": id}).to_string(),
        )
        .unwrap();
        let typed = |folder: &Path| {
            json!({"display": "typed", "pastedContents": {}, "timestamp": 1, "project": folder})
                .to_string()
        };
        let history = config.join("history.jsonl");
        std::fs::write(
            &history,
            format!("{}\n{}\n", typed(&workspace), typed(&workspace.join("sub"))),
        )
        .unwrap();
        let plan = |typed: usize| claude_cli::LocalOutput {
            text: format!(
                "\nPurge plan for {}:\n\n  dir:    {}\n           project transcripts (.jsonl) and memory/\n  filter: {}\n           {typed} prompt(s) typed in this project\n\n\nPurging deletes data only on this computer, not anything stored by Anthropic.\nDry run: 2 item(s) would be deleted.\n",
                workspace.display(),
                project.display(),
                history.display()
            ),
            warning: None,
        };
        let refusal = inspect(&workspace, &config, plan(2)).err();
        assert!(
            refusal.is_some(),
            "one of the two prompts the filter removes was typed in another folder"
        );
        assert!(
            refusal
                .unwrap()
                .contains(&format!("({})", workspace.join("sub").display())),
            "the refusal names the subfolder to purge first"
        );

        // With the subfolder purged first, what is left is this folder's:
        // its own rows, one written with a trailing separator.
        std::fs::write(
            &history,
            format!(
                "{}\n{}\n",
                typed(&workspace),
                typed(Path::new(&format!("{}/", workspace.display())))
            ),
        )
        .unwrap();
        assert!(inspect(&workspace, &config, plan(2)).is_ok());
        assert!(
            inspect(&workspace, &config, plan(3)).is_err(),
            "a count that is not this folder's rows is refused"
        );
    }

    /// The real CLI files a subfolder's sessions in a project directory of
    /// their own and lists it in the folder's plan.
    #[test]
    fn a_plan_with_a_subfolders_sessions_names_the_subfolder() {
        let root = tempfile::tempdir().unwrap();
        let root = native_path_identity(&root.path().canonicalize().unwrap());
        let config = root.join("claude");
        let workspace = root.join("work");
        let sub = workspace.join("sub");
        let ours = config.join("projects/work");
        let theirs = config.join("projects/work-sub");
        for (dir, cwd, id) in [
            (&ours, &workspace, "550e8400-e29b-41d4-a716-446655440000"),
            (&theirs, &sub, "550e8400-e29b-41d4-a716-446655440001"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(
                dir.join(format!("{id}.jsonl")),
                json!({"cwd": cwd, "sessionId": id}).to_string(),
            )
            .unwrap();
        }
        let plan = claude_cli::LocalOutput {
            text: format!(
                "Purge plan for {}:\n\n  dir:    {}\n  dir:    {}\n\nDry run: 2 item(s) would be deleted.\n",
                workspace.display(),
                ours.display(),
                theirs.display()
            ),
            warning: None,
        };
        let refusal = inspect(&workspace, &config, plan).err().unwrap();
        assert!(
            refusal.contains(&format!("({})", sub.display())),
            "{refusal}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_no_longer_there_is_named_through_what_is_left_of_its_path() {
        let root = tempfile::tempdir().unwrap();
        let root = native_path_identity(&root.path().canonicalize().unwrap());
        let real = root.join("real");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, root.join("link")).unwrap();
        let path = |text: String| AgentPath::new(text).unwrap();
        let gone = root.join("link/ws/sub");
        assert_eq!(
            project(&path(gone.display().to_string())).unwrap(),
            real.join("ws/sub"),
            "the CLI keys a folder by its real path"
        );
        assert_eq!(
            project(&path(root.join("link").display().to_string())).unwrap(),
            real
        );
        std::fs::write(real.join("file"), "").unwrap();
        assert!(
            project(&path(real.join("file").display().to_string()))
                .unwrap_err()
                .contains("is not a folder")
        );
        assert!(project(&path(format!("{}/real/../other", root.display()))).is_err());
    }
}
