//! One vendor project per cascade, so policy never changes another conversation.
use super::{connect::Client, launch_options};
use serde_json::{Value, json};
use synchord_protocol::{
    AgentPath, SessionConfigChangeBehavior, SessionConfigChoice, SessionConfigOption,
    SessionConfigValue, SessionSnapshot,
};

pub(super) fn resolve(
    requested: Option<&str>,
    restored: Option<&SessionSnapshot>,
) -> Result<String, String> {
    let saved = restored
        .and_then(|s| s.config_options.iter().find(|o| o.id == "permission_mode"))
        .and_then(|o| match &o.current_value {
            SessionConfigValue::String(v) => Some(v.as_str()),
            _ => None,
        });
    let mode = requested.or(saved).unwrap_or(if restored.is_some() {
        "ask"
    } else {
        "full-access"
    });
    let mode = if mode == "server-default" {
        "always-approve"
    } else {
        mode
    };
    if [
        "ask",
        "accept-edits",
        "always-approve",
        "auto",
        "full-access",
    ]
    .contains(&mode)
    {
        Ok(mode.into())
    } else {
        Err(format!("Unknown Antigravity permission mode: {mode}"))
    }
}
pub(crate) fn choices() -> Vec<SessionConfigChoice> {
    choices_with_sandbox(super::process::known_sandbox_available())
}

pub(crate) fn choices_with_sandbox(sandbox_available: Option<bool>) -> Vec<SessionConfigChoice> {
    let auto_description = if sandbox_available == Some(false) {
        "Unavailable without the terminal sandbox: the server falls back to asking before commands run (Ask before actions)."
    } else {
        "Automatically decide if commands run. Terminal commands automatically proceed inside the sandbox. A command that needs to leave the sandbox proceeds only if an agent judges it reversible, and otherwise requests review. Each file-tool write into Antigravity's customization folders or Git's configuration requests review. A command in the sandbox can still write a hook, and hooks and plugins run outside it."
    };
    [
        ("full-access", "Full access", "Automatically executes tools without the terminal sandbox"),
        ("always-approve", "Automatic in sandbox", "Automatically executes commands in the terminal sandbox; additional access still requires a decision, as does each file-tool write into Antigravity's customization folders or Git's configuration. A command in the sandbox can still write a hook, and hooks and plugins run outside it"),
        ("auto", "Auto", auto_description),
        ("accept-edits", "Accept edits", "Automatically approves file reads and edits inside this conversation's workspace and added folders (and /tmp); terminal commands, edits outside those folders, web fetches, external MCP tools and each write into Antigravity's customization folders or Git's configuration still require approval"),
        ("ask", "Ask before actions", "Native permission requests require approval; conversation grants apply only to the action approved"),
    ]
    .into_iter()
    .map(|(value, name, description)| SessionConfigChoice {
        value: value.into(),
        name: name.into(),
        description: Some(description.into()),
    })
    .collect()
}
pub(super) fn option(mode: &str) -> SessionConfigOption {
    SessionConfigOption{id:"permission_mode".into(),name:"Permission mode".into(),description:Some("Applies to this conversation's private Antigravity project; no shared settings are changed".into()),category:Some("mode".into()),current_value:SessionConfigValue::String(mode.into()),choices:choices(),change_behavior:SessionConfigChangeBehavior::Live}
}
fn preset(mode: &str) -> &'static str {
    match mode {
        "ask" | "accept-edits" => "AGENT_PERMISSION_PRESET_REQUEST_REVIEW",
        "always-approve" => "AGENT_PERMISSION_PRESET_DEFAULT",
        "auto" => "AGENT_PERMISSION_PRESET_AUTO",
        "full-access" => "AGENT_PERMISSION_PRESET_TURBO",
        _ => unreachable!("validated permission mode"),
    }
}
fn settings(mode: &str) -> Value {
    let (sandbox, policy, files) = match mode {
        "ask" | "accept-edits" => (false, "OFF", "ASK"),
        "always-approve" => (true, "PROCEED_IN_SANDBOX", "DENY"),
        "auto" => (true, "AUTO", "ASK"),
        "full-access" => (false, "EAGER", "ALLOW"),
        _ => unreachable!("validated permission mode"),
    };
    json!({"sandboxMode":sandbox,"autoExecutionPolicy":format!("CASCADE_COMMANDS_AUTO_EXECUTION_{policy}"),
        "fileAccessPolicy":format!("AGENT_SETTING_POLICY_{files}"),"permissionPreset":preset(mode)})
}
fn conversation_annotations_request(id: &str, previous_mode: Option<&str>, mode: &str) -> Value {
    let mut annotations = json!({
        "permissionPreset": preset(mode),
    });
    if mode == "accept-edits" {
        annotations["cliSettings"] = json!({
            "agentMode": "CLI_AGENT_MODE_ACCEPT_EDITS",
        });
    } else if previous_mode == Some("accept-edits") {
        annotations["cliSettings"] = json!({
            "agentMode": "CLI_AGENT_MODE_DEFAULT",
        });
    }
    json!({
        "cascadeId": id,
        "annotations": annotations,
        "mergeAnnotations": true,
    })
}
/// Permission modes where ordinary workspace file edits proceed without asking
/// while writes to Antigravity customization paths and Git configuration still
/// require explicit user approval (`effectiveGrants.ask`). Verified live on
/// language server 2.34.0: `effectiveGrants.ask` overrides `defaultGrants.allow`
/// under `REQUEST_REVIEW` (`accept-edits`), `DEFAULT` (`always-approve`), and
/// `AUTO` (`auto`). `full-access` (`TURBO`) is left untouched.
pub(super) fn asks_for_protected_writes(mode: &str) -> bool {
    matches!(mode, "accept-edits" | "always-approve" | "auto")
}

/// Apply per-turn `toolConfig.permissionConfig` overrides:
/// - In every permission mode, Synchord's own state directory is denied via
///   `effectiveGrants.deny`.
/// - `"ask"` explicitly adds `write_file(*)` to `effectiveGrants.ask` so all
///   file writes prompt for review.
/// - `"accept-edits"`, `"always-approve"`, and `"auto"` leave ordinary
///   workspace writes unprompted and add `write_file(...)` `effectiveGrants.ask`
///   rules for Antigravity's customization directories, manifest-registered
///   plugin/customization directories, and Git configuration locations so a
///   model cannot silently write executable hooks, plugins, or Git config
///   without approval.
/// - `"full-access"` adds no `effectiveGrants.ask` rules.
pub(super) fn apply_turn_permission_config(
    mode: &str,
    protected: &launch_options::ProtectedWriteScope,
    cascade_config: &mut Value,
) {
    push_effective_grants(cascade_config, "deny", protected.state_grants());
    if mode == "ask" {
        push_effective_grants(cascade_config, "ask", &["write_file(*)".to_owned()]);
    } else if asks_for_protected_writes(mode) {
        push_effective_grants(cascade_config, "ask", &protected.all_grants());
    }
}

fn push_effective_grants(cascade_config: &mut Value, bucket: &str, grants: &[String]) {
    if grants.is_empty() {
        return;
    }
    let slot = &mut cascade_config["plannerConfig"]["toolConfig"]["permissionConfig"]["effectiveGrants"]
        [bucket];
    let list = match slot.as_array_mut() {
        Some(existing) => existing,
        None => {
            *slot = Value::Array(Vec::new());
            slot.as_array_mut().expect("array just assigned")
        }
    };
    for grant in grants {
        if !list
            .iter()
            .any(|entry| entry.as_str() == Some(grant.as_str()))
        {
            list.push(Value::String(grant.clone()));
        }
    }
}

/// Pass extra conversation directories as `cascadeConfig.dynamicWorkspaceUris`.
/// Measured on 2.34.0: `trajectory.metadata.workspaceUris` is fixed at
/// `StartCascade`, while `dynamicWorkspaceUris` grants workspace-scoped file
/// access to added folders immediately on the next turn and revokes it as soon
/// as a folder is removed.
pub(super) fn apply_turn_dynamic_workspaces(
    directories: &[String],
    cascade_config: &mut Value,
) -> Result<(), String> {
    if directories.is_empty() {
        return Ok(());
    }
    let uris = directories
        .iter()
        .map(|folder| file_uri(folder))
        .collect::<Result<Vec<_>, _>>()?;
    cascade_config["dynamicWorkspaceUris"] = json!(uris);
    Ok(())
}

pub(super) fn workspace_uris(
    workspace: &AgentPath,
    directories: &[String],
) -> Result<Vec<String>, String> {
    std::iter::once(workspace.as_str())
        .chain(directories.iter().map(String::as_str))
        .map(file_uri)
        .collect()
}
/// Set the conversation-scoped permission preset on an existing root cascade.
/// From 2.31.0+, `JetskiHubSettingsStore` ignores `ProjectSettings` unless a
/// project is owned by a sidecar, while `CascadeManager.applyDynamicConfig`
/// honors `cascade.Annotations.PermissionPreset` (`UpdateConversationAnnotations`
/// with `mergeAnnotations: true`). Retries briefly on `failed_precondition` in
/// case `MendelStateCache` is still completing its initial startup poll.
pub(super) async fn apply_conversation_preset(
    client: &Client,
    id: &str,
    mode: &str,
) -> Result<(), String> {
    apply_conversation_preset_transition(client, id, None, mode).await
}

pub(super) async fn apply_conversation_preset_transition(
    client: &Client,
    id: &str,
    previous_mode: Option<&str>,
    mode: &str,
) -> Result<(), String> {
    let request = conversation_annotations_request(id, previous_mode, mode);
    let mut attempt = 0;
    loop {
        match client.call("UpdateConversationAnnotations", &request).await {
            Ok(_) => return Ok(()),
            Err(error)
                if error == "Antigravity local server returned failed_precondition"
                    && attempt < 10 =>
            {
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
            Err(error) => return Err(error),
        }
    }
}
fn name(id: &str) -> String {
    format!("Synchord conversation {id}")
}
pub(crate) fn is_windows_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn is_wsl_share_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("wsl.localhost") || host.eq_ignore_ascii_case("wsl$")
}

/// An Agent path as the `file://` URI the server names it by. The path is
/// the Agent's own (Linux `/`, Windows `C:\` or a WSL UNC share), so it is written here,
/// segment by segment, rather than by the rules of whichever platform agentd
/// was built for.
pub(crate) fn file_uri(path: &str) -> Result<String, String> {
    let missing = || "Antigravity needs an absolute Agent workspace path".to_owned();
    if path.contains('\0') {
        return Err(missing());
    }
    if let Some(segments) = path.strip_prefix('/') {
        let mut uri = reqwest::Url::parse("file:///").map_err(|_| missing())?;
        uri.path_segments_mut()
            .map_err(|_| missing())?
            .pop_if_empty()
            .extend(segments.split('/'));
        return Ok(uri.to_string());
    }
    if is_windows_drive(path) {
        let (drive, rest) = (&path[..2], &path[3..]);
        let mut uri = reqwest::Url::parse(&format!("file:///{drive}/")).map_err(|_| missing())?;
        if !rest.is_empty() {
            uri.path_segments_mut()
                .map_err(|_| missing())?
                .pop_if_empty()
                .extend(rest.split(['/', '\\']));
        }
        return Ok(uri.to_string());
    }
    if let Some((host, rest)) = path
        .strip_prefix(r"\\")
        .and_then(|p| p.split_once(['/', '\\']))
        && is_wsl_share_host(host)
        && !rest.is_empty()
        && !rest.starts_with(['/', '\\'])
    {
        let mut uri = reqwest::Url::parse("file:///").map_err(|_| missing())?;
        uri.set_host(Some(host)).map_err(|_| missing())?;
        uri.path_segments_mut()
            .map_err(|_| missing())?
            .pop_if_empty()
            .extend(rest.split(['/', '\\']));
        return Ok(uri.to_string());
    }
    Err(missing())
}

/// The Agent path a `file://` URI names, or `None` for anything else.
pub(crate) fn uri_path(uri: &str) -> Option<String> {
    let uri = reqwest::Url::parse(uri).ok()?;
    if uri.scheme() != "file" {
        return None;
    }
    let host = match uri.host_str() {
        None | Some("" | "localhost") => None,
        Some(host) if is_wsl_share_host(host) => Some(host),
        _ => return None,
    };
    let encoded = uri.path().as_bytes();
    let mut path = Vec::with_capacity(encoded.len());
    let mut at = 0;
    while at < encoded.len() {
        let hex = |index: usize| {
            encoded
                .get(index)
                .and_then(|digit| (*digit as char).to_digit(16))
        };
        match (encoded[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                path.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, _, _) => {
                path.push(byte);
                at += 1;
            }
        }
    }
    let decoded = String::from_utf8(path).ok().filter(|s| !s.contains('\0'))?;
    if let Some(host) = host {
        let relative = decoded.strip_prefix('/')?;
        if relative.is_empty() || relative.starts_with(['/', '\\']) {
            return None;
        }
        return Some(format!("\\\\{host}\\{}", relative.replace('/', "\\")));
    }
    let bytes = decoded.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/')
    {
        let drive_path = &decoded[1..];
        return Some(if drive_path.len() == 2 {
            format!("{drive_path}\\")
        } else {
            drive_path.replace('/', "\\")
        });
    }
    Some(decoded)
}

pub(super) async fn create(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    mode: &str,
) -> Result<(), String> {
    create_with_directories(client, id, workspace, &[], mode).await
}

fn resources(workspace: &AgentPath, directories: &[String]) -> Result<Vec<Value>, String> {
    std::iter::once(workspace.as_str())
        .chain(directories.iter().map(String::as_str))
        .map(|folder| file_uri(folder).map(|uri| json!({"folderUri":uri})))
        .collect()
}

pub(super) async fn create_with_directories(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    directories: &[String],
    mode: &str,
) -> Result<(), String> {
    let project = json!({"id":id,"name":name(id),"isWorkspaceOnly":false,"projectResources":{"resources":resources(workspace,directories)?},"settings":settings(mode)});

    client
        .call("CreateProject", &json!({"project":project}))
        .await?;
    Ok(())
}

/// Read only this adapter's UUID project and preserve everything except its
/// explicit policy. Another project's settings are never adopted or rewritten.
pub(super) async fn change_with_directories_from(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    directories: &[String],
    previous_mode: Option<&str>,
    mode: &str,
) -> Result<(), String> {
    change_directories_inner(
        client,
        id,
        workspace,
        directories,
        previous_mode,
        mode,
        true,
        false,
    )
    .await
}

/// Update only the extra folder roots on this conversation's verified private
/// project, keeping its primary workspace root and policy intact.
pub(super) async fn update_directories(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    previous: &[String],
    next: &[String],
) -> Result<(), String> {
    let result = client.call("ReadProject", &json!({"id":id})).await?;
    let mut project = result
        .get("project")
        .cloned()
        .ok_or("Antigravity private project is missing")?;
    let expected_previous = resources(workspace, previous)?;
    let expected_next = resources(workspace, next)?;
    let actual = project
        .pointer("/projectResources/resources")
        .and_then(Value::as_array)
        .ok_or("Antigravity project resources are missing")?;
    let conversations = project
        .pointer("/projectConversations/conversations")
        .and_then(Value::as_array);
    let matches_previous = actual.len() == expected_previous.len()
        && actual
            .iter()
            .zip(&expected_previous)
            .all(|(a, b)| a["folderUri"] == b["folderUri"]);
    if project["id"].as_str() != Some(id)
        || project["name"].as_str() != Some(&name(id))
        || !matches_previous
        || conversations.is_some_and(|rows| {
            rows.iter()
                .any(|r| r["conversationId"].as_str() != Some(id))
        })
    {
        return Err(
            "Antigravity private project ownership does not match this conversation".into(),
        );
    }
    if expected_next == expected_previous {
        return Ok(());
    }
    let original = project.clone();
    project["projectResources"]["resources"] = json!(expected_next);
    client
        .call("UpdateProject", &json!({"project":project}))
        .await?;
    let check = client.call("ReadProject", &json!({"id":id})).await?;
    if check.pointer("/project/projectResources/resources")
        != project.pointer("/projectResources/resources")
    {
        let _ = client
            .call("UpdateProject", &json!({"project":original}))
            .await;
        return Err("Antigravity did not confirm the conversation's folders.".into());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn change_directories_inner(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    directories: &[String],
    previous_mode: Option<&str>,
    mode: &str,
    apply_preset: bool,
    sync_directories: bool,
) -> Result<(), String> {
    let result = client.call("ReadProject", &json!({"id":id})).await?;
    let mut project = result
        .get("project")
        .cloned()
        .ok_or("Antigravity private project is missing")?;
    let expected = resources(workspace, directories)?;
    let actual = project
        .pointer("/projectResources/resources")
        .and_then(Value::as_array)
        .ok_or("Antigravity project resources are missing")?;
    let conversations = project
        .pointer("/projectConversations/conversations")
        .and_then(Value::as_array);
    let exact_roots = actual.len() == expected.len()
        && actual
            .iter()
            .zip(&expected)
            .all(|(a, b)| a["folderUri"] == b["folderUri"]);
    let primary_root_matches = actual
        .first()
        .is_some_and(|first| first["folderUri"] == expected[0]["folderUri"]);
    if project["id"].as_str() != Some(id)
        || project["name"].as_str() != Some(&name(id))
        || !(exact_roots || (sync_directories && primary_root_matches))
        || conversations.is_some_and(|rows| {
            rows.iter()
                .any(|r| r["conversationId"].as_str() != Some(id))
        })
    {
        return Err(
            "Antigravity private project ownership does not match this conversation".into(),
        );
    }
    let target = settings(mode);
    let settings_differ = project["settings"].get("permissionPreset")
        != target.get("permissionPreset")
        || project["settings"].get("sandboxMode") != target.get("sandboxMode")
        || project["settings"].get("autoExecutionPolicy") != target.get("autoExecutionPolicy")
        || project["settings"].get("fileAccessPolicy") != target.get("fileAccessPolicy");
    let roots_differ = !exact_roots;
    if settings_differ || roots_differ {
        if settings_differ {
            if !project["settings"].is_object() {
                project["settings"] = json!({});
            }
            for (key, value) in target.as_object().unwrap() {
                project["settings"][key] = value.clone();
            }
        }
        if roots_differ {
            project["projectResources"]["resources"] = json!(expected);
        }
        client
            .call("UpdateProject", &json!({"project":project}))
            .await?;
        if roots_differ {
            let check = client.call("ReadProject", &json!({"id":id})).await?;
            if check.pointer("/project/projectResources/resources")
                != project.pointer("/projectResources/resources")
            {
                return Err("Antigravity did not retain the conversation's folders.".into());
            }
        }
    }
    if apply_preset {
        apply_conversation_preset_transition(client, id, previous_mode, mode).await
    } else {
        Ok(())
    }
}

/// Remove the project this adapter made for conversation `id`, and nothing
/// else: one read back under another name is someone's own.
pub(super) async fn delete(client: &Client, id: &str) -> Result<(), String> {
    let result = client.call("ReadProject", &json!({"id":id})).await?;
    if result.pointer("/project/id").and_then(Value::as_str) != Some(id)
        || result.pointer("/project/name").and_then(Value::as_str) != Some(&name(id))
    {
        return Err("Antigravity project is not this conversation's".into());
    }
    client.call("DeleteProject", &json!({"id":id})).await?;
    Ok(())
}

pub(super) async fn resume(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    mode: &str,
    trajectory: &Value,
) -> Result<(), String> {
    resume_with_directories(client, id, workspace, &[], mode, trajectory).await
}

pub(super) async fn resume_with_directories(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    directories: &[String],
    mode: &str,
    trajectory: &Value,
) -> Result<(), String> {
    resume_directories_inner(client, id, workspace, directories, mode, trajectory, true).await
}

pub(super) async fn resume_side_with_directories(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    directories: &[String],
    mode: &str,
    trajectory: &Value,
) -> Result<(), String> {
    resume_directories_inner(client, id, workspace, directories, mode, trajectory, false).await
}

async fn resume_directories_inner(
    client: &Client,
    id: &str,
    workspace: &AgentPath,
    directories: &[String],
    mode: &str,
    trajectory: &Value,
    apply_preset: bool,
) -> Result<(), String> {
    let project = trajectory
        .pointer("/trajectory/metadata/projectId")
        .and_then(Value::as_str);
    match project {
        Some(project) if project != id => Err(
            "Antigravity conversation belongs to another project; its policy was not changed"
                .into(),
        ),
        Some(_) => {
            change_directories_inner(
                client,
                id,
                workspace,
                directories,
                None,
                mode,
                apply_preset,
                apply_preset,
            )
            .await
        }
        None => Err("This older Antigravity server conversation has no private permission project; its history remains readable, but a new conversation is required for verified policy isolation".into()),
    }
}

pub(super) async fn relocate(
    client: &Client,
    id: &str,
    from: &AgentPath,
    to: &AgentPath,
    directories: &[String],
    apply: bool,
) -> Result<(), String> {
    let result = client.call("ReadProject", &json!({"id":id})).await?;
    let mut project = result
        .get("project")
        .cloned()
        .ok_or("Antigravity private project is missing")?;
    let old = resources(from, directories)?;
    let new = resources(to, directories)?;
    let actual = project
        .pointer("/projectResources/resources")
        .and_then(Value::as_array)
        .ok_or("Antigravity private project resources are missing")?;
    let matches = |expected: &[Value]| {
        actual.len() == expected.len()
            && actual
                .iter()
                .zip(expected)
                .all(|(a, b)| a["folderUri"] == b["folderUri"])
    };
    if project["id"].as_str() != Some(id)
        || project["name"].as_str() != Some(&name(id))
        || !(matches(&old) || matches(&new))
        || project
            .pointer("/projectConversations/conversations")
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                rows.iter()
                    .any(|r| r["conversationId"].as_str() != Some(id))
            })
    {
        return Err(
            "Antigravity private project ownership or root differs; relocation refused".into(),
        );
    }
    if !apply || matches(&new) {
        return Ok(());
    }
    project["projectResources"]["resources"] = json!(new);
    client
        .call("UpdateProject", &json!({"project":project}))
        .await?;
    let check = client.call("ReadProject", &json!({"id":id})).await?;
    if check.pointer("/project/projectResources/resources")
        != project.pointer("/projectResources/resources")
    {
        return Err("Antigravity did not retain the relocated project roots".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same on every platform agentd is built for: these are the Agent's
    /// paths, and the server compares the URI it was given.
    #[test]
    fn agent_paths_and_their_file_uris_are_written_the_same_everywhere() {
        assert_eq!(
            file_uri("/home/me/projects/shop").unwrap(),
            "file:///home/me/projects/shop"
        );
        assert_eq!(
            file_uri("/home/me/a b/#1 (copy)/文件").unwrap(),
            "file:///home/me/a%20b/%231%20(copy)/%E6%96%87%E4%BB%B6"
        );
        assert_eq!(file_uri("/").unwrap(), "file:///");
        assert_eq!(
            file_uri(r"C:\Users\me\projects\shop").unwrap(),
            "file:///C:/Users/me/projects/shop"
        );
        assert_eq!(
            file_uri("C:/Users/me/projects/shop").unwrap(),
            "file:///C:/Users/me/projects/shop"
        );
        assert_eq!(
            file_uri(r"C:\Users\SAMPLE USER\#1 (copy)\文件").unwrap(),
            "file:///C:/Users/SAMPLE%20USER/%231%20(copy)/%E6%96%87%E4%BB%B6"
        );
        assert_eq!(file_uri(r"C:\").unwrap(), "file:///C:/");
        assert_eq!(file_uri("C:/").unwrap(), "file:///C:/");
        assert!(file_uri("relative/path").is_err());
        assert!(file_uri("C:").is_err());
        assert!(file_uri(r"C:relative\path").is_err());
        assert!(file_uri(r"\\server\share").is_err());
        for path in [
            "/home/me/projects/shop",
            "/home/me/a b/#1 (copy)/文件",
            "/work/100%/x",
            r"C:\Users\me\projects\shop",
            r"C:\Users\SAMPLE USER\#1 (copy)\文件",
            r"C:\work\100%\x",
            r"C:\",
        ] {
            assert_eq!(uri_path(&file_uri(path).unwrap()).as_deref(), Some(path));
        }
        assert_eq!(
            uri_path("file:///work/output.txt").as_deref(),
            Some("/work/output.txt")
        );
        assert_eq!(
            uri_path("file:///C:/work/output.txt").as_deref(),
            Some(r"C:\work\output.txt")
        );
        assert_eq!(
            uri_path("file:///c%3A/Users/me/shop").as_deref(),
            Some(r"c:\Users\me\shop")
        );
        assert_eq!(uri_path("file:///C:").as_deref(), Some(r"C:\"));
        assert_eq!(
            uri_path("file://localhost/C:/work/output.txt").as_deref(),
            Some(r"C:\work\output.txt")
        );
        assert_eq!(uri_path("https://example.com/work"), None);
        assert_eq!(uri_path("file://elsewhere/work"), None);
        assert_eq!(uri_path("/work/output.txt"), None);
        assert_eq!(uri_path(r"C:\work\output.txt"), None);
    }

    #[test]
    fn windows_wsl_resources_keep_the_unc_workspace() {
        let path = r"\\wsl.localhost\Ubuntu\home\me\A B\#1 文件";
        let uri = "file://wsl.localhost/Ubuntu/home/me/A%20B/%231%20%E6%96%87%E4%BB%B6";
        assert_eq!(file_uri(path).unwrap(), uri);
        assert_eq!(uri_path(uri).as_deref(), Some(path));
        let share = r"\\wsl$\Ubuntu";
        assert_eq!(file_uri(share).unwrap(), "file://wsl$/Ubuntu");
        assert_eq!(uri_path("file://wsl$/Ubuntu").as_deref(), Some(share));
        assert!(file_uri(r"\\wsl.localhost").is_err());
        assert_eq!(uri_path("file://wsl.localhost/"), None);
    }

    #[test]
    fn conversation_annotations_requests_merge_only_the_validated_permission_preset() {
        assert_eq!(
            settings("full-access"),
            json!({
                "sandboxMode": false,
                "autoExecutionPolicy": "CASCADE_COMMANDS_AUTO_EXECUTION_EAGER",
                "fileAccessPolicy": "AGENT_SETTING_POLICY_ALLOW",
                "permissionPreset": "AGENT_PERMISSION_PRESET_TURBO"
            })
        );
        assert_eq!(
            conversation_annotations_request("conv-1", None, "full-access"),
            json!({
                "cascadeId": "conv-1",
                "annotations": { "permissionPreset": "AGENT_PERMISSION_PRESET_TURBO" },
                "mergeAnnotations": true
            })
        );
        assert_eq!(
            settings("always-approve"),
            json!({
                "sandboxMode": true,
                "autoExecutionPolicy": "CASCADE_COMMANDS_AUTO_EXECUTION_PROCEED_IN_SANDBOX",
                "fileAccessPolicy": "AGENT_SETTING_POLICY_DENY",
                "permissionPreset": "AGENT_PERMISSION_PRESET_DEFAULT"
            })
        );
        assert_eq!(
            conversation_annotations_request("conv-1", None, "always-approve"),
            json!({
                "cascadeId": "conv-1",
                "annotations": { "permissionPreset": "AGENT_PERMISSION_PRESET_DEFAULT" },
                "mergeAnnotations": true
            })
        );
        assert_eq!(
            settings("ask"),
            json!({
                "sandboxMode": false,
                "autoExecutionPolicy": "CASCADE_COMMANDS_AUTO_EXECUTION_OFF",
                "fileAccessPolicy": "AGENT_SETTING_POLICY_ASK",
                "permissionPreset": "AGENT_PERMISSION_PRESET_REQUEST_REVIEW"
            })
        );
        assert_eq!(
            conversation_annotations_request("conv-1", None, "ask"),
            json!({
                "cascadeId": "conv-1",
                "annotations": { "permissionPreset": "AGENT_PERMISSION_PRESET_REQUEST_REVIEW" },
                "mergeAnnotations": true
            })
        );
        assert_eq!(
            settings("accept-edits"),
            json!({
                "sandboxMode": false,
                "autoExecutionPolicy": "CASCADE_COMMANDS_AUTO_EXECUTION_OFF",
                "fileAccessPolicy": "AGENT_SETTING_POLICY_ASK",
                "permissionPreset": "AGENT_PERMISSION_PRESET_REQUEST_REVIEW"
            })
        );
        assert_eq!(
            conversation_annotations_request("conv-1", None, "accept-edits"),
            json!({
                "cascadeId": "conv-1",
                "annotations": {
                    "permissionPreset": "AGENT_PERMISSION_PRESET_REQUEST_REVIEW",
                    "cliSettings": { "agentMode": "CLI_AGENT_MODE_ACCEPT_EDITS" }
                },
                "mergeAnnotations": true
            })
        );
        assert_eq!(
            conversation_annotations_request("conv-1", Some("accept-edits"), "ask"),
            json!({
                "cascadeId": "conv-1",
                "annotations": {
                    "permissionPreset": "AGENT_PERMISSION_PRESET_REQUEST_REVIEW",
                    "cliSettings": { "agentMode": "CLI_AGENT_MODE_DEFAULT" }
                },
                "mergeAnnotations": true
            })
        );
        assert_eq!(
            settings("auto"),
            json!({
                "sandboxMode": true,
                "autoExecutionPolicy": "CASCADE_COMMANDS_AUTO_EXECUTION_AUTO",
                "fileAccessPolicy": "AGENT_SETTING_POLICY_ASK",
                "permissionPreset": "AGENT_PERMISSION_PRESET_AUTO"
            })
        );
        assert_eq!(
            conversation_annotations_request("conv-1", None, "auto"),
            json!({
                "cascadeId": "conv-1",
                "annotations": { "permissionPreset": "AGENT_PERMISSION_PRESET_AUTO" },
                "mergeAnnotations": true
            })
        );
        assert_eq!(resolve(Some("auto"), None).unwrap(), "auto");
        let saved_auto = crate::session::snapshot_saved_in("auto");
        assert_eq!(resolve(None, Some(&saved_auto)).unwrap(), "auto");
        assert_eq!(resolve(Some("accept-edits"), None).unwrap(), "accept-edits");
        let saved_accept = crate::session::snapshot_saved_in("accept-edits");
        assert_eq!(resolve(None, Some(&saved_accept)).unwrap(), "accept-edits");
        let with_sandbox = choices_with_sandbox(Some(true));
        let auto_choice = with_sandbox.iter().find(|c| c.value == "auto").unwrap();
        assert_eq!(auto_choice.name, "Auto");
        assert!(
            auto_choice
                .description
                .as_deref()
                .unwrap()
                .starts_with("Automatically decide if commands run.")
        );
        let accept_choice = with_sandbox
            .iter()
            .find(|c| c.value == "accept-edits")
            .unwrap();
        assert_eq!(accept_choice.name, "Accept edits");
        assert!(
            accept_choice
                .description
                .as_deref()
                .unwrap()
                .contains("terminal commands")
        );
        let without_sandbox = choices_with_sandbox(Some(false));
        let fallback_choice = without_sandbox.iter().find(|c| c.value == "auto").unwrap();
        assert!(
            fallback_choice
                .description
                .as_deref()
                .unwrap()
                .contains("falls back to asking")
        );
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let sub = repo.join("packages").join("app");
        let extra_repo = temp.path().join("extra-repo");
        let extra_sub = extra_repo.join("lib");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(extra_repo.join(".git")).unwrap();
        std::fs::create_dir_all(&extra_sub).unwrap();
        let extra_dirs = vec![extra_sub.to_string_lossy().into_owned()];
        let home_dir = temp.path().join("home");
        let config_dir = home_dir.join(".gemini").join("config");
        let builtin_dir = home_dir
            .join(".gemini")
            .join("antigravity-synchord")
            .join("builtin");
        let state_dir = temp.path().join("state");
        let ctx = launch_options::TurnContext {
            workspace: &sub,
            directories: &extra_dirs,
            home_folder: &home_dir,
            config_folder: &config_dir,
            builtin_folder: &builtin_dir,
            state_folder: &state_dir,
        };
        let protected = launch_options::ProtectedWriteScope::resolve_sync(ctx);
        let state_grant = format!("write_file({})", state_dir.display());
        let denies_state = |cfg: &Value| {
            cfg.pointer("/plannerConfig/toolConfig/permissionConfig/effectiveGrants/deny")
                .and_then(Value::as_array)
                .is_some_and(|list| {
                    list.iter()
                        .any(|entry| entry.as_str() == Some(&state_grant))
                })
        };

        let mut ask_cfg = json!({"plannerConfig": {}});
        apply_turn_permission_config("ask", &protected, &mut ask_cfg);
        assert_eq!(
            ask_cfg["plannerConfig"]["toolConfig"]["permissionConfig"]["effectiveGrants"]["ask"],
            json!(["write_file(*)"])
        );
        assert!(denies_state(&ask_cfg), "{ask_cfg}");

        for protected_mode in ["accept-edits", "always-approve", "auto"] {
            let mut mode_cfg = json!({"plannerConfig": {}});
            apply_turn_permission_config(protected_mode, &protected, &mut mode_cfg);
            assert!(denies_state(&mode_cfg), "{protected_mode}: {mode_cfg}");
            let mode_ask = mode_cfg
                .pointer("/plannerConfig/toolConfig/permissionConfig/effectiveGrants/ask")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("{protected_mode} missing ask array: {mode_cfg}"));
            let has_ask = |rule: &str| mode_ask.iter().any(|entry| entry.as_str() == Some(rule));
            assert!(!has_ask("write_file(*)"));
            for dot in [".agents", ".agent", "_agents", "_agent"] {
                assert!(has_ask(&format!("write_file({dot})")));
                assert!(has_ask(&format!("write_file({})", sub.join(dot).display())));
                assert!(has_ask(&format!(
                    "write_file({})",
                    repo.join("packages").join(dot).display()
                )));
                assert!(has_ask(&format!(
                    "write_file({})",
                    repo.join(dot).display()
                )));
                assert!(has_ask(&format!(
                    "write_file({})",
                    extra_sub.join(dot).display()
                )));
                assert!(has_ask(&format!(
                    "write_file({})",
                    extra_repo.join(dot).display()
                )));
            }
            assert!(has_ask("write_file(.git)"));
            assert!(has_ask(&format!(
                "write_file({})",
                repo.join(".git").display()
            )));
            assert!(has_ask(&format!(
                "write_file({})",
                extra_repo.join(".git").display()
            )));
            assert!(has_ask(&format!("write_file({})", config_dir.display())));
            assert!(has_ask(&format!("write_file({})", builtin_dir.display())));
        }

        // Full access asks nothing, but still denies Synchord's state.
        let mut full_cfg = json!({"plannerConfig": {}});
        apply_turn_permission_config("full-access", &protected, &mut full_cfg);
        assert!(
            full_cfg
                .pointer("/plannerConfig/toolConfig/permissionConfig/effectiveGrants/ask")
                .is_none(),
            "full-access must not set effectiveGrants.ask: {full_cfg}"
        );
        assert!(denies_state(&full_cfg), "{full_cfg}");
        let mut dyn_cfg = json!({"plannerConfig": {}});
        apply_turn_dynamic_workspaces(&[], &mut dyn_cfg).unwrap();
        assert!(dyn_cfg.get("dynamicWorkspaceUris").is_none());
        apply_turn_dynamic_workspaces(&["/work/extra".to_owned()], &mut dyn_cfg).unwrap();
        assert_eq!(
            dyn_cfg["dynamicWorkspaceUris"],
            json!(["file:///work/extra"])
        );
    }

    #[tokio::test]
    async fn conversation_preset_applies_after_ownership_checks_and_retries_mendel_startup_lag() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        // The Agent's own path: one with a drive where agentd runs on Windows.
        let (root, folder) = if cfg!(windows) {
            (r"C:\work\repo", "file:///C:/work/repo")
        } else {
            ("/work/repo", "file:///work/repo")
        };

        let server = tokio::spawn(async move {
            let mut annotation_attempts = 0usize;
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let recorded = Arc::clone(&recorded);
                let current_attempt = annotation_attempts;
                let mut buf = vec![0u8; 16384];
                let mut total = 0usize;
                let header_end = loop {
                    let n = socket.read(&mut buf[total..]).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    total += n;
                    if let Some(pos) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&buf[..header_end]);
                let first_line = headers.lines().next().unwrap_or("");
                let method = first_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .rsplit('/')
                    .next()
                    .unwrap_or("")
                    .to_owned();
                let content_len: usize = headers
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                while total < header_end + content_len {
                    let n = socket.read(&mut buf[total..]).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    total += n;
                }
                let body: Value =
                    serde_json::from_slice(&buf[header_end..header_end + content_len]).unwrap();
                recorded.lock().unwrap().push((method.clone(), body));
                let (status, reply) = match method.as_str() {
                    "ReadProject" => (
                        "200 OK",
                        json!({
                            "project": {
                                "id": "conv-1",
                                "name": "Synchord conversation conv-1",
                                "projectResources": {
                                    "resources": [{ "folderUri": folder }]
                                },
                                "projectConversations": {
                                    "conversations": [{ "conversationId": "conv-1" }]
                                },
                                "settings": settings("full-access")
                            }
                        }),
                    ),
                    "UpdateConversationAnnotations" if current_attempt == 0 => {
                        annotation_attempts += 1;
                        ("400 Bad Request", json!({ "code": "failed_precondition" }))
                    }
                    "UpdateConversationAnnotations" => {
                        annotation_attempts += 1;
                        ("200 OK", json!({}))
                    }
                    _ => ("200 OK", json!({})),
                };
                let payload = serde_json::to_vec(&reply).unwrap();
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
                socket.write_all(&payload).await.unwrap();
            }
        });

        let client = Client::new(port, "csrf-token".into(), 1).unwrap();
        let workspace = AgentPath::new(root).unwrap();
        let trajectory = json!({
            "trajectory": { "metadata": { "projectId": "conv-1" } }
        });

        // Project settings already match "full-access", so UpdateProject is skipped,
        // while UpdateConversationAnnotations retries past the initial failed_precondition
        // and sets AGENT_PERMISSION_PRESET_TURBO with mergeAnnotations: true.
        resume(&client, "conv-1", &workspace, "full-access", &trajectory)
            .await
            .unwrap();

        // A conversation belonging to another project is refused before any RPC.
        let foreign = json!({
            "trajectory": { "metadata": { "projectId": "other-project" } }
        });
        assert!(
            resume(&client, "conv-1", &workspace, "full-access", &foreign)
                .await
                .is_err()
        );

        server.abort();
        let seen = calls.lock().unwrap().clone();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].0, "ReadProject");
        assert_eq!(seen[1].0, "UpdateConversationAnnotations");
        assert_eq!(seen[2].0, "UpdateConversationAnnotations");
        assert_eq!(
            seen[2].1,
            json!({
                "cascadeId": "conv-1",
                "annotations": { "permissionPreset": "AGENT_PERMISSION_PRESET_TURBO" },
                "mergeAnnotations": true
            })
        );
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn a_restored_conversation_without_a_mode_asks() {
        let mut snapshot = crate::session::snapshot_saved_in("full-access");
        snapshot.config_options.clear();
        assert_eq!(resolve(None, Some(&snapshot)).unwrap(), "ask");
        assert_eq!(resolve(None, None).unwrap(), "full-access");
        assert_eq!(
            resolve(Some("full-access"), Some(&snapshot)).unwrap(),
            "full-access"
        );
    }
}
