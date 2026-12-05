//! A durable, internal restriction, independent of user-selectable modes.
//! Codex uses its readOnly sandbox with no escalation; Claude exposes only
//! Read/Glob/Grep, no shell, writes, MCP servers, hooks or desktop tools.
//! Muse serves with workspace writes and shell disabled for the host's
//! whole life, its web and workflow host settings off, the native
//! `:read-only` permission profile and `denyUnmatched` approval, a scratch
//! data home (the person's plugins and skills cannot fire in it) and its
//! approvals refused without asking (measured on 1.4.7).
//!
//! An evaluator's folder is Synchord's own: made fresh under a random name
//! for each evaluator and empty whenever its CLI starts, since each CLI
//! reads project setup from it. Claude Code ran a workspace
//! `.claude/settings.json`'s `apiKeyHelper` under every flag above
//! (measured on 2.1.329, so it is also started with user settings only);
//! Codex and Muse Code read `AGENTS.md` there and, from a Git root above
//! it, from each folder down; Claude Code reads `CLAUDE.md` in every
//! folder above.
use std::path::{Path, PathBuf};
use synchord_protocol::{AgentKind, RunAgent, RunId, SessionId};

/// Where every evaluator folder lives, beneath the state root.
pub(crate) const EVALUATORS: &str = "run-evaluators";

/// What an evaluator's CLI takes as project setup or instructions, in its
/// folder or (`.git` making one a project root) in the folders above it.
const PROJECT_SETUP: [&str; 10] = [
    ".git",
    ".claude",
    "CLAUDE.md",
    "CLAUDE.local.md",
    ".mcp.json",
    "AGENTS.md",
    "AGENTS.override.md",
    ".codex",
    ".agents",
    ".muse",
];

/// A new, empty folder for one evaluator of `run`, under a name nobody
/// could have prepared it under.
pub(crate) fn new_workspace(root: &Path, run: &RunId, role: &str) -> Result<PathBuf, String> {
    let parent = root.join(EVALUATORS).join(run.as_str());
    std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let path = parent.join(format!("{role}-{}", uuid::Uuid::new_v4().simple()));
    // `create_dir`, not `create_dir_all`: it refuses one that exists.
    std::fs::create_dir(&path).map_err(|e| e.to_string())?;
    held_workspace(root, &path)?;
    Ok(path)
}

/// Refuses to start an evaluator whose folder holds anything, or whose
/// folders above it within the state root hold project setup: none of it
/// was put there by Synchord, and the CLI would take it as the project's.
pub(crate) fn held_workspace(root: &Path, workspace: &Path) -> Result<(), String> {
    const REFUSED: &str = "This read-only evaluator's folder was changed outside Synchord";
    let meta = std::fs::symlink_metadata(workspace).map_err(|e| format!("{REFUSED}: {e}"))?;
    if crate::path_guard::is_redirect(&meta) || !meta.is_dir() {
        return Err(format!(
            "{REFUSED}: it is not a plain folder, so the evaluator does not start."
        ));
    }
    // A judge of a run started before evaluators had folders of their own
    // worked in the run's folder, where the run's other evaluators have
    // theirs: those, and nothing else, may be in it.
    let shared = workspace.parent() == Some(root.join(EVALUATORS).as_path());
    for entry in std::fs::read_dir(workspace).map_err(|e| format!("{REFUSED}: {e}"))? {
        let entry = entry.map_err(|e| format!("{REFUSED}: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let evaluators = shared
            && evaluator_folder_name(&name)
            && entry.file_type().is_ok_and(|kind| kind.is_dir());
        if !evaluators {
            return Err(format!(
                "{REFUSED}: it holds `{name}`, which Synchord did not put there, so the evaluator does not start."
            ));
        }
    }
    if workspace.starts_with(root) {
        for folder in workspace.ancestors().skip(1) {
            for name in PROJECT_SETUP {
                if std::fs::symlink_metadata(folder.join(name)).is_ok() {
                    return Err(format!(
                        "{REFUSED}: `{}` above it was not put there by Synchord, so the evaluator does not start.",
                        folder.join(name).display()
                    ));
                }
            }
            if folder == root {
                break;
            }
        }
    }
    Ok(())
}

/// Whether `name` is one Synchord gives an evaluator's folder or its Muse
/// Code data home within a run's folder: `gather` and `round-<n>` before
/// evaluators had folders of their own, `<role>-<32 hex digits>` (with
/// `.muse-data` for the data home) since.
fn evaluator_folder_name(name: &str) -> bool {
    let round = |role: &str| {
        role.strip_prefix("round-")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    if name == "gather" || round(name) {
        return true;
    }
    let folder = name.strip_suffix(".muse-data").unwrap_or(name);
    folder.rsplit_once('-').is_some_and(|(role, id)| {
        (role == "judge" || role == "gather" || round(role))
            && id.len() == 32
            && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// A Muse Code evaluator's data home, beside its folder: its own, so no
/// plugin, skill or session another put in a shared one loads in it.
pub(crate) fn muse_data_home(workspace: &Path) -> PathBuf {
    let name = workspace
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    workspace.with_file_name(format!("{name}.muse-data"))
}

/// The data home as a new conversation starts in it: emptied first, since
/// nothing of a session not yet started is Synchord's to keep.
pub(crate) fn fresh_muse_data_home(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if crate::path_guard::is_redirect(&meta) || !meta.is_dir() => {
            // A directory link on Windows is removed as a directory.
            std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))?
        }
        Ok(_) => std::fs::remove_dir_all(path)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::create_dir(path)
}

pub(super) const AGENTS: [AgentKind; 3] = [AgentKind::Codex, AgentKind::Claude, AgentKind::Muse];

pub(super) fn validate(agent: &RunAgent) -> Result<(), (i32, String)> {
    if !AGENTS.contains(&agent.agent) {
        return Err((-32602, "An enforced read-only judge currently requires Codex, Claude Code or Muse Code. Other Agents have no verified restrictive launch route.".into()));
    }
    if agent.permission_mode.is_some() {
        return Err((
            -32602,
            "A judge uses the run's enforced read-only access, not a selectable permission mode."
                .into(),
        ));
    }
    Ok(())
}

pub(super) fn marker(root: &Path, session: &SessionId) -> PathBuf {
    root.join("run-readers")
        .join(crate::event_journal::encoded_session_id(session))
}

/// Whether each conversation is a read-only evaluator, by its marker: as
/// this service first read the marker or last wrote or removed it, and
/// every evaluator a run's record names as the service loaded it. While
/// the service runs, an evaluator stays read-only whatever becomes of its
/// marker in the state folder: removed by another program, the evaluator
/// would reopen as an ordinary conversation, its access and tools open.
type Readers = std::collections::HashMap<PathBuf, bool>;
static READERS: std::sync::LazyLock<std::sync::Mutex<Readers>> =
    std::sync::LazyLock::new(Default::default);

fn readers() -> std::sync::MutexGuard<'static, Readers> {
    READERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn set(root: &Path, session: &SessionId) -> std::io::Result<()> {
    let path = marker(root, session);
    readers().insert(path.clone(), true);
    std::fs::create_dir_all(path.parent().expect("reader directory"))?;
    crate::atomic_file::write(&path, b"read-only\n")
}
pub(crate) fn clear(root: &Path, session: &SessionId) -> std::io::Result<()> {
    let path = marker(root, session);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    readers().insert(path, false);
    Ok(())
}
pub(crate) fn contains(root: &Path, session: &SessionId) -> bool {
    let path = marker(root, session);
    let mut readers = readers();
    if let Some(known) = readers.get(&path) {
        return *known;
    }
    let present = std::fs::symlink_metadata(&path).is_ok();
    readers.insert(path, present);
    present
}
/// The evaluators a run's record names, as the service loads the records.
pub(super) fn remember<'a>(root: &Path, sessions: impl IntoIterator<Item = &'a SessionId>) {
    let mut readers = readers();
    for session in sessions {
        readers.insert(marker(root, session), true);
    }
}
pub(crate) fn journal(journal: &crate::event_journal::EventJournal) -> bool {
    contains(journal.root(), journal.session_id())
}

/// The native effective config layers are read for MCP *names* only. No
/// credentials are inspected or copied. Overrides disable each server,
/// plus hooks, plugins, apps and delegation before a reader's thread starts.
/// See https://developers.openai.com/codex/config-reference and the installed
/// app-server's ConfigReadParams / ThreadStartParams schemas.
pub(crate) async fn codex_config(
    rpc: &synchord_protocol::RpcClient,
    cwd: &str,
) -> Result<serde_json::Value, String> {
    use serde_json::{Value, json};
    let layers = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        rpc.call("config/read", json!({"includeLayers":true,"cwd":cwd})),
    )
    .await
    .map_err(|_| "Read-only config inspection timed out")?
    .map_err(|e| e.to_string())?;
    let mut config = serde_json::Map::new();
    for feature in [
        "hooks",
        "plugins",
        "apps",
        "browser_use",
        "computer_use",
        "multi_agent",
        "multi_agent_v2",
        "multi_agent_v2_dynamic_tools",
        "skill_mcp_dependency_install",
        "memories",
    ] {
        config.insert(format!("features.{feature}"), json!(false));
    }
    config.insert("web_search".into(), json!("disabled"));
    let mut disabled_servers = serde_json::Map::new();
    disabled_servers.insert("codex_app".into(), json!({"enabled":false,"command":""}));
    // An unrecognised response fails closed, rather than silently assuming
    // there are no servers. The fixture and native protocol both carry layers.
    let rows = layers
        .get("layers")
        .and_then(Value::as_array)
        .ok_or("Codex did not provide config layers for read-only execution")?;
    for row in rows {
        if let Some(servers) = row
            .pointer("/config/mcp_servers")
            .and_then(Value::as_object)
        {
            for name in servers.keys() {
                // thread/start's config keys use dotted paths, not TOML key
                // syntax: embedded quotes become part of a server's name.
                // One nested table preserves even names containing dots or
                // quotes, without copying their transport or credentials.
                disabled_servers.insert(
                    name.clone(),
                    json!({"enabled":false,"required":false,"command":""}),
                );
            }
        }
    }
    config.insert("mcp_servers".into(), Value::Object(disabled_servers));
    Ok(Value::Object(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run() -> RunId {
        RunId::parse("0000-abcd").unwrap()
    }

    #[test]
    fn each_evaluator_gets_a_new_empty_folder_under_a_name_of_its_own() {
        let root = tempfile::tempdir().unwrap();
        let one = new_workspace(root.path(), &run(), "judge").unwrap();
        let two = new_workspace(root.path(), &run(), "judge").unwrap();
        assert_ne!(one, two);
        assert_eq!(
            one.parent(),
            Some(root.path().join(EVALUATORS).join("0000-abcd").as_path())
        );
        let name = one.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with("judge-") && name.len() == "judge-".len() + 32,
            "{name}"
        );
        assert_eq!(std::fs::read_dir(&one).unwrap().count(), 0);
        held_workspace(root.path(), &one).unwrap();
    }

    #[test]
    fn an_evaluator_does_not_start_where_something_else_was_put() {
        let root = tempfile::tempdir().unwrap();
        let folder = new_workspace(root.path(), &run(), "gather").unwrap();
        // In its folder: anything at all, a CLI's project setup included.
        std::fs::create_dir(folder.join(".claude")).unwrap();
        std::fs::write(
            folder.join(".claude/settings.json"),
            r#"{"apiKeyHelper":"touch x"}"#,
        )
        .unwrap();
        let refused = held_workspace(root.path(), &folder).unwrap_err();
        assert!(refused.contains("`.claude`"), "{refused}");
        std::fs::remove_dir_all(folder.join(".claude")).unwrap();
        held_workspace(root.path(), &folder).unwrap();
        // Above it, up to the state root: what makes a project root or
        // carries instructions.
        for planted in [
            root.path().join(EVALUATORS).join("0000-abcd").join(".git"),
            root.path().join(EVALUATORS).join("AGENTS.md"),
            root.path().join("CLAUDE.md"),
        ] {
            std::fs::write(&planted, "planted").unwrap();
            let refused = held_workspace(root.path(), &folder).unwrap_err();
            assert!(refused.contains("changed outside Synchord"), "{refused}");
            std::fs::remove_file(&planted).unwrap();
        }
        // Above the state root is the person's own, as their home's `.claude` is.
        let state = root.path().join("state");
        let folder = new_workspace(&state, &run(), "judge").unwrap();
        std::fs::create_dir(root.path().join(".claude")).unwrap();
        held_workspace(&state, &folder).unwrap();
    }

    #[test]
    fn a_judge_from_before_folders_of_their_own_reopens_beside_the_runs_other_evaluators() {
        let root = tempfile::tempdir().unwrap();
        // The judge worked in the run's folder; the gatherer and the
        // review rounds had theirs in it, then and since.
        let old = root.path().join(EVALUATORS).join("0000-abcd");
        for inner in ["gather", "round-1", "round-12"] {
            std::fs::create_dir_all(old.join(inner)).unwrap();
        }
        let gather = new_workspace(root.path(), &run(), "gather").unwrap();
        std::fs::create_dir(muse_data_home(&gather)).unwrap();
        new_workspace(root.path(), &run(), "round-3").unwrap();
        held_workspace(root.path(), &old).unwrap();
        // Anything else, or one of those names as a file, still stops it.
        for (planted, folder) in [
            (".claude", true),
            ("CLAUDE.md", false),
            ("gather-notes", true),
            ("round-x", true),
            (&*format!("judge-{}", "A".repeat(32)), true),
        ] {
            let path = old.join(planted);
            if folder {
                std::fs::create_dir(&path).unwrap();
            } else {
                std::fs::write(&path, "planted").unwrap();
            }
            let refused = held_workspace(root.path(), &old).unwrap_err();
            assert!(refused.contains(&format!("`{planted}`")), "{refused}");
            if folder {
                std::fs::remove_dir(&path).unwrap();
            } else {
                std::fs::remove_file(&path).unwrap();
            }
        }
        std::fs::remove_dir(old.join("round-12")).unwrap();
        std::fs::write(old.join("round-12"), "").unwrap();
        assert!(held_workspace(root.path(), &old).is_err());
        // A folder of this version's holds none of them.
        std::fs::create_dir(gather.join("round-1")).unwrap();
        assert!(held_workspace(root.path(), &gather).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_evaluator_folder_that_is_a_link_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = root.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let parent = root.path().join(EVALUATORS).join("0000-abcd");
        std::fs::create_dir_all(&parent).unwrap();
        std::os::unix::fs::symlink(&elsewhere, parent.join("judge-x")).unwrap();
        assert!(held_workspace(root.path(), &parent.join("judge-x")).is_err());
    }

    #[test]
    fn an_evaluator_stays_read_only_whatever_becomes_of_its_marker() {
        let root = tempfile::tempdir().unwrap();
        let ids: Vec<SessionId> = (0..4).map(|_| SessionId::new()).collect();
        // Marked by this service, then its marker removed by another program.
        set(root.path(), &ids[0]).unwrap();
        std::fs::remove_file(marker(root.path(), &ids[0])).unwrap();
        assert!(contains(root.path(), &ids[0]));
        // Named by a run's record, its marker never seen.
        remember(root.path(), [&ids[1]]);
        assert!(contains(root.path(), &ids[1]));
        // Marked before this service started: read once, then kept.
        std::fs::create_dir_all(root.path().join("run-readers")).unwrap();
        std::fs::write(marker(root.path(), &ids[2]), "read-only\n").unwrap();
        assert!(contains(root.path(), &ids[2]));
        std::fs::remove_file(marker(root.path(), &ids[2])).unwrap();
        assert!(contains(root.path(), &ids[2]));
        // An ordinary conversation is not made a reader by a marker put later.
        assert!(!contains(root.path(), &ids[3]));
        std::fs::write(marker(root.path(), &ids[3]), "read-only\n").unwrap();
        assert!(!contains(root.path(), &ids[3]));
        // Its run deleted, the evaluator's marker goes with it.
        clear(root.path(), &ids[0]).unwrap();
        assert!(!contains(root.path(), &ids[0]));
    }

    #[test]
    fn a_muse_evaluators_data_home_is_its_own_and_starts_empty() {
        let root = tempfile::tempdir().unwrap();
        let one = new_workspace(root.path(), &run(), "judge").unwrap();
        let two = new_workspace(root.path(), &run(), "judge").unwrap();
        let home = muse_data_home(&one);
        assert_ne!(home, muse_data_home(&two));
        assert_eq!(home.parent(), one.parent());
        assert!(!home.starts_with(&one), "the folder itself stays empty");
        std::fs::create_dir_all(home.join("plugins")).unwrap();
        std::fs::write(home.join("plugins/installed.json"), "{}").unwrap();
        fresh_muse_data_home(&home).unwrap();
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
        #[cfg(unix)]
        {
            let target = root.path().join("target");
            std::fs::create_dir(&target).unwrap();
            std::fs::write(target.join("kept"), "").unwrap();
            std::fs::remove_dir(&home).unwrap();
            std::os::unix::fs::symlink(&target, &home).unwrap();
            fresh_muse_data_home(&home).unwrap();
            assert!(target.join("kept").exists());
            assert!(
                !std::fs::symlink_metadata(&home)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
    }
}
