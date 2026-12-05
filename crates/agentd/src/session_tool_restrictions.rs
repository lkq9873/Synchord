//! Launch options belong to a conversation across native restarts and
//! forks. Keep them outside the version-1 sidebar index.
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use synchord_protocol::{
    AgentKind, CodexWebSearchMode, CreateSessionParams, INTERNAL_ERROR, MuseSandboxNetwork,
    RpcClient, RpcRequest, SessionId, SessionLaunchOptions, SessionToolRestrictions,
    SnapshotParams,
};

pub(crate) const DIRECTORY: &str = "session-tool-restrictions";
const MAX_BYTES: u64 = 128 * 1024;
const MAX_PROMPT_BYTES: usize = 16 * 1024;
pub(crate) const MUSE_SANDBOX_REQUIRED: &str =
    "Muse Code's sandbox network setting requires a sandboxed permission mode.";
/// Muse Code and Antigravity could be started without commands or without
/// file writes (until 2026-11-29). Such a conversation still wrote files
/// other programs run, so it could not be held to running nothing; one
/// started then keeps the Agent's own switch.
pub(crate) const NO_COMMANDS_OR_WRITES: &str =
    "New conversations can no longer be started without commands or without file writes.";
pub(crate) const CODEX_CACHED_SANDBOX_REQUIRED: &str =
    "Codex's cached web search requires a sandboxed permission mode.";

/// Each conversation's record as this service first read it or last wrote
/// it, by state directory and file: while the service runs, a conversation
/// keeps the limits it was started or opened with, whatever its file says
/// later: a model that can write there must not lift its conversation's own
/// limits by rewriting the file. A conversation with no record is
/// remembered as such.
type Remembered = std::collections::HashMap<PathBuf, Option<Record>>;
static REMEMBERED: std::sync::LazyLock<std::sync::Mutex<Remembered>> =
    std::sync::LazyLock::new(Default::default);

fn remembered() -> std::sync::MutexGuard<'static, Remembered> {
    REMEMBERED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    agent: AgentKind,
    restrictions: SessionToolRestrictions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    append_system_prompt: Option<String>,
}

pub(crate) fn validate_create(params: &CreateSessionParams) -> Result<(), String> {
    validate_prompt(params.agent, params.append_system_prompt.as_deref())?;
    let Some(restrictions) = &params.tool_restrictions else {
        return Ok(());
    };
    if restrictions.disable_write == Some(true) || restrictions.disable_shell == Some(true) {
        return Err(NO_COMMANDS_OR_WRITES.into());
    }
    validate(params.agent, restrictions)?;
    if params.agent == AgentKind::Grok
        && restrictions.disable_web_tools == Some(true)
        && params.web_search == Some(true)
    {
        return Err("Grok Build's web search cannot be enabled and disabled together.".into());
    }
    if restrictions.sandbox_network.is_some()
        && matches!(
            params.permission_mode.as_deref(),
            None | Some("full-access")
        )
    {
        return Err(MUSE_SANDBOX_REQUIRED.into());
    }
    if restrictions.web_search_mode == Some(CodexWebSearchMode::Cached)
        && matches!(
            params.permission_mode.as_deref(),
            None | Some(crate::codex_session::CODEX_DEFAULT_PERMISSION)
        )
    {
        return Err(CODEX_CACHED_SANDBOX_REQUIRED.into());
    }
    Ok(())
}

fn validate_prompt(agent: AgentKind, prompt: Option<&str>) -> Result<(), String> {
    let Some(text) = prompt else { return Ok(()) };
    if !matches!(
        agent,
        AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity
    ) {
        return Err(
            "An appended system prompt at conversation creation is available for Claude Code, Codex, and Antigravity."
                .into(),
        );
    }
    if text.trim().is_empty() || text.len() > MAX_PROMPT_BYTES || text.contains('\0') {
        return Err(
            "Enter a nonempty appended system prompt of at most 16 KiB without NUL characters."
                .into(),
        );
    }
    Ok(())
}

fn validate(agent: AgentKind, restrictions: &SessionToolRestrictions) -> Result<(), String> {
    use AgentKind::{Antigravity, Claude, Codex, Grok, Muse};
    if agent == Antigravity
        && (restrictions.allow_tools.is_some() || restrictions.disallow_tools.is_some())
    {
        return Err(
            "Antigravity's language server does not support built-in tool lists on its default agent."
                .into(),
        );
    }
    if agent == Grok
        && (restrictions.allow_tools.is_some() || restrictions.disallow_tools.is_some())
    {
        return Err("Grok Build's ACP transport does not support built-in tool lists.".into());
    }
    let fields: [(bool, &str, &[AgentKind]); 9] = [
        (restrictions.allow_tools.is_some(), "allowTools", &[Claude]),
        (
            restrictions.disallow_tools.is_some(),
            "disallowTools",
            &[Claude],
        ),
        (
            restrictions.disable_web_tools.is_some(),
            "disableWebTools",
            &[Grok, Muse],
        ),
        (
            restrictions.disable_subagents.is_some(),
            "disableSubagents",
            &[Grok],
        ),
        (
            restrictions.disable_write.is_some(),
            "disableWrite",
            &[Muse, Antigravity],
        ),
        (
            restrictions.disable_shell.is_some(),
            "disableShell",
            &[Muse, Antigravity],
        ),
        (
            restrictions.disable_request_user_input.is_some(),
            "disableRequestUserInput",
            &[Muse],
        ),
        (
            restrictions.sandbox_network.is_some(),
            "sandboxNetwork",
            &[Muse],
        ),
        (
            restrictions.web_search_mode.is_some(),
            "webSearchMode",
            &[Codex],
        ),
    ];
    for (specified, name, supported) in fields {
        if specified && !supported.contains(&agent) {
            return Err(format!(
                "This Agent does not support the {name} tool restriction."
            ));
        }
    }
    for (globs, tools) in [
        (false, restrictions.allow_tools.as_deref()),
        (true, restrictions.disallow_tools.as_deref()),
    ] {
        let names = tools.unwrap_or_default();
        if names.len() > 64 || names.iter().any(|name| !valid_name(name, globs)) {
            return Err("Use up to 64 tool names of at most 128 characters. Denied tools may use * wildcards.".into());
        }
    }
    Ok(())
}

fn valid_name(name: &str, globs: bool) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.len() <= 128
        && (globs || !name.eq_ignore_ascii_case("default"))
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'_' | b'-' | b'.' | b':')
                || (globs && byte == b'*')
        })
}

pub(crate) fn codex_search(config: &mut Map<String, Value>, mode: Option<CodexWebSearchMode>) {
    if let Some(mode) = mode {
        config.insert("web_search".to_owned(), json!(mode));
    }
}

pub(crate) fn antigravity_deny_grants(restrictions: &SessionToolRestrictions) -> Vec<&'static str> {
    let mut grants = Vec::new();
    if restrictions.disable_write == Some(true) {
        grants.push("write_file(*)");
    }
    if restrictions.disable_shell == Some(true) {
        grants.extend(["command(*)", "unsandboxed(*)"]);
    }
    grants
}

pub(crate) fn muse_args(restrictions: &SessionToolRestrictions) -> Vec<&'static str> {
    let mut args = Vec::new();
    for (enabled, flag) in [
        (restrictions.disable_write, "--disable-write"),
        (restrictions.disable_shell, "--disable-shell"),
        (
            restrictions.disable_request_user_input,
            "--disable-request-user-input",
        ),
    ] {
        if enabled == Some(true) {
            args.push(flag);
        }
    }
    if restrictions.disable_web_tools == Some(true) {
        args.extend([
            "-c",
            "tools.web_search.mode=\"off\"",
            "-c",
            "tools.web_fetch.enabled=false",
        ]);
    }
    if let Some(mode) = restrictions.sandbox_network {
        let value = match mode {
            MuseSandboxNetwork::Restricted => "restricted",
            MuseSandboxNetwork::ProxyOnly => "proxy-only",
            MuseSandboxNetwork::Enabled => "enabled",
        };
        args.extend(["--sandbox-network", value]);
    }
    args
}

fn path(root: &Path, id: &SessionId) -> PathBuf {
    root.join(DIRECTORY).join(format!(
        "{}.json",
        crate::event_journal::encoded_session_id(id)
    ))
}

fn read_record(root: &Path, id: &SessionId) -> io::Result<Option<Record>> {
    let file = path(root, id);
    if let Some(record) = remembered().get(&file) {
        return Ok(record.clone());
    }
    let record = read_record_file(&file)?;
    // The first read wins: another read that raced this one keeps its copy.
    Ok(remembered().entry(file).or_insert(record).clone())
}

fn read_record_file(file: &Path) -> io::Result<Option<Record>> {
    let file = match fs::File::open(file) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("tool restriction record is too large"));
    }
    let record: Record = serde_json::from_slice(&bytes)?;
    validate(record.agent, &record.restrictions).map_err(io::Error::other)?;
    validate_prompt(record.agent, record.append_system_prompt.as_deref())
        .map_err(io::Error::other)?;
    Ok(Some(record))
}

pub(crate) fn read(
    root: &Path,
    id: &SessionId,
    agent: AgentKind,
) -> Result<SessionToolRestrictions, String> {
    Ok(read_launch_options(root, id, agent)?.tool_restrictions)
}

pub(crate) fn read_launch_options(
    root: &Path,
    id: &SessionId,
    agent: AgentKind,
) -> Result<SessionLaunchOptions, String> {
    Ok(record_for(root, id, agent)?
        .map(|record| SessionLaunchOptions {
            tool_restrictions: record.restrictions,
            append_system_prompt: record.append_system_prompt,
        })
        .unwrap_or_default())
}

/// Read from the durable identity and its options file. Closed sessions can
/// answer this without taking a runtime slot or touching their history.
async fn read_for_session(
    state: &crate::ServerState,
    id: &SessionId,
) -> Result<SessionLaunchOptions, (i32, String)> {
    let store = state.durable_store.lock().await;
    launch_options_of(&store, id)
}

/// A listed conversation's launch options, by its durable identity.
pub(crate) fn launch_options_of(
    store: &crate::persistence::DurableStore,
    id: &SessionId,
) -> Result<SessionLaunchOptions, (i32, String)> {
    let stored = store
        .session(id)
        .ok_or_else(|| (-32001, "session not found".to_owned()))?;
    // A saved attached side uses the same launch options as its parent.
    let source = stored
        .attached_to
        .as_ref()
        .map_or(id, |parent| &parent.session_id);
    read_launch_options(store.root(), source, stored.agent).map_err(|error| (INTERNAL_ERROR, error))
}

pub(crate) async fn handle_read(
    client: &RpcClient,
    state: &crate::ServerState,
    request: RpcRequest,
) -> crate::RequestOutcome {
    let result = match serde_json::from_value::<SnapshotParams>(request.params) {
        Ok(params) => read_for_session(state, &params.session_id).await,
        Err(error) => Err((-32602, format!("invalid params: {error}"))),
    };
    match result {
        Ok(options) => {
            client
                .respond_success(request.id, serde_json::to_value(options)?)
                .await?
        }
        Err((code, error)) => client.respond_error(request.id, code, error).await?,
    }
    Ok(true)
}

fn record_for(root: &Path, id: &SessionId, agent: AgentKind) -> Result<Option<Record>, String> {
    let saved = read_record(root, id).map_err(|error| {
        format!("Could not read this conversation's tool restrictions: {error}")
    })?;
    match saved {
        Some(record) if record.agent != agent => {
            Err("The saved tool restrictions belong to a different Agent.".into())
        }
        saved => Ok(saved),
    }
}

fn write_record(root: &Path, id: &SessionId, record: &Record) -> io::Result<()> {
    fs::create_dir_all(root.join(DIRECTORY))?;
    let file = path(root, id);
    crate::atomic_file::write(&file, &serde_json::to_vec(record)?)?;
    remembered().insert(file, Some(record.clone()));
    Ok(())
}

pub(crate) fn save(
    root: &Path,
    id: &SessionId,
    agent: AgentKind,
    restrictions: Option<&SessionToolRestrictions>,
    append_system_prompt: Option<&str>,
) -> io::Result<()> {
    let restrictions = restrictions.cloned().unwrap_or_default();
    if restrictions != SessionToolRestrictions::default() || append_system_prompt.is_some() {
        write_record(
            root,
            id,
            &Record {
                agent,
                restrictions,
                append_system_prompt: append_system_prompt.map(str::to_owned),
            },
        )?;
    } else {
        // Started without any: a record written for it later is not its.
        remembered().insert(path(root, id), None);
    }
    Ok(())
}

/// A service opening its store reads the records afresh.
pub(crate) fn forget_remembered(root: &Path) {
    let directory = root.join(DIRECTORY);
    remembered().retain(|file, _| file.parent() != Some(directory.as_path()));
}

pub(crate) fn copy(root: &Path, source: &SessionId, fork: &SessionId) -> io::Result<()> {
    if let Some(record) = read_record(root, source)? {
        write_record(root, fork, &record)?;
    }
    Ok(())
}

pub(crate) fn prune_except(root: &Path, retained: &[SessionId]) -> io::Result<()> {
    let files = match fs::read_dir(root.join(DIRECTORY)) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let keep: std::collections::HashSet<_> = retained.iter().map(|id| path(root, id)).collect();
    let directory = root.join(DIRECTORY);
    remembered()
        .retain(|file, _| file.parent() != Some(directory.as_path()) || keep.contains(file));
    for entry in files {
        let entry = entry?;
        if entry.file_type()?.is_file() && !keep.contains(&entry.path()) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appended_system_prompts_are_bounded_by_bytes_for_claude_codex_and_antigravity() {
        let limit = "é".repeat(MAX_PROMPT_BYTES / 2);
        for agent in [AgentKind::Claude, AgentKind::Codex, AgentKind::Antigravity] {
            assert!(validate_prompt(agent, Some(&limit)).is_ok());
            for invalid in [" \n\t", "a\0b", &format!("{limit}a")] {
                assert!(validate_prompt(agent, Some(invalid)).is_err());
            }
        }
        for agent in [AgentKind::Grok, AgentKind::Muse] {
            assert!(validate_prompt(agent, None).is_ok());
            assert!(
                validate_prompt(agent, Some("One line."))
                    .unwrap_err()
                    .contains("Claude Code, Codex, and Antigravity")
            );
        }
    }

    #[test]
    fn creation_refuses_unsupported_or_conflicting_controls() {
        let create = |agent, restrictions, fields: Value| {
            let mut params =
                json!({"agent":agent, "projectless":true, "toolRestrictions":restrictions});
            params
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            validate_create(&serde_json::from_value(params).unwrap())
        };
        assert!(
            create(
                "claude",
                json!({"allowTools":[],"disallowTools":["mcp__*"]}),
                json!({})
            )
            .is_ok()
        );
        assert!(create("claude", json!({"allowTools":["Read,Write"]}), json!({})).is_err());
        assert!(
            create("grok", json!({"allowTools":["read_file"]}), json!({}))
                .unwrap_err()
                .contains("ACP")
        );
        assert!(
            create(
                "grok",
                json!({"disableWebTools":true}),
                json!({"webSearch":true})
            )
            .is_err()
        );
        assert_eq!(
            create("muse", json!({"sandboxNetwork":"restricted"}), json!({})),
            Err(MUSE_SANDBOX_REQUIRED.into())
        );
        assert!(
            create(
                "muse",
                json!({"sandboxNetwork":"restricted"}),
                json!({"permissionMode":"onRequest"})
            )
            .is_ok()
        );
        assert_eq!(
            create("codex", json!({"webSearchMode":"cached"}), json!({})),
            Err(CODEX_CACHED_SANDBOX_REQUIRED.into())
        );
        assert!(
            create(
                "codex",
                json!({"webSearchMode":"cached"}),
                json!({"permissionMode":"read-only"})
            )
            .is_ok()
        );
        assert!(create("antigravity", json!({}), json!({})).is_ok());
        // Offered until 2026-11-29.
        for agent in ["muse", "antigravity"] {
            for gone in [json!({"disableWrite":true}), json!({"disableShell":true})] {
                assert_eq!(
                    create(agent, gone, json!({})),
                    Err(NO_COMMANDS_OR_WRITES.into())
                );
            }
            assert!(
                create(
                    agent,
                    json!({"disableWrite":false,"disableShell":false}),
                    json!({})
                )
                .is_ok()
            );
        }
        assert!(
            create(
                "antigravity",
                json!({"allowTools":["read_file"]}),
                json!({})
            )
            .unwrap_err()
            .contains("built-in tool lists")
        );
        assert!(
            create(
                "antigravity",
                json!({"disallowTools":["run_command"]}),
                json!({})
            )
            .unwrap_err()
            .contains("built-in tool lists")
        );
        for unsupported in [
            json!({"disableWebTools":true}),
            json!({"disableSubagents":true}),
            json!({"disableRequestUserInput":true}),
            json!({"sandboxNetwork":"restricted"}),
            json!({"webSearchMode":"disabled"}),
        ] {
            assert!(create("antigravity", unsupported, json!({})).is_err());
        }
        assert_eq!(
            antigravity_deny_grants(&SessionToolRestrictions {
                disable_write: Some(true),
                disable_shell: Some(true),
                ..Default::default()
            }),
            ["write_file(*)", "command(*)", "unsandboxed(*)"]
        );
        assert_eq!(
            antigravity_deny_grants(&SessionToolRestrictions {
                disable_write: Some(false),
                disable_shell: Some(false),
                ..Default::default()
            }),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn the_start_restrictions_survive_forking_and_a_damaged_record_is_not_ignored() {
        let root = tempfile::tempdir().unwrap();
        let source = SessionId::new();
        let fork = SessionId::new();
        let restrictions = SessionToolRestrictions {
            disable_write: Some(true),
            disable_shell: Some(true),
            disable_web_tools: Some(true),
            disable_request_user_input: Some(true),
            sandbox_network: Some(MuseSandboxNetwork::Restricted),
            ..Default::default()
        };
        save(
            root.path(),
            &source,
            AgentKind::Muse,
            Some(&restrictions),
            None,
        )
        .unwrap();
        copy(root.path(), &source, &fork).unwrap();
        let copied = read(root.path(), &fork, AgentKind::Muse).unwrap();
        assert_eq!(copied, restrictions);
        assert_eq!(
            muse_args(&copied),
            [
                "--disable-write",
                "--disable-shell",
                "--disable-request-user-input",
                "-c",
                "tools.web_search.mode=\"off\"",
                "-c",
                "tools.web_fetch.enabled=false",
                "--sandbox-network",
                "restricted"
            ]
        );
        assert!(read(root.path(), &fork, AgentKind::Codex).is_err());
        fs::write(path(root.path(), &fork), b"{").unwrap();
        // Kept as read while the service runs; read afresh when it starts.
        assert_eq!(
            read(root.path(), &fork, AgentKind::Muse).unwrap(),
            restrictions
        );
        forget_remembered(root.path());
        assert!(read(root.path(), &fork, AgentKind::Muse).is_err());
        prune_except(root.path(), &[source]).unwrap();
        assert!(!path(root.path(), &fork).exists());
    }
}
