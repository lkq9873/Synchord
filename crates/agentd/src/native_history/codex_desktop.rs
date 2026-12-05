//! Foreign stores are read as rollouts only. Never open their databases,
//! configuration or auth. A native fork in the local profile keeps its own
//! history index and immutable archived predecessors across cold resumes.
use super::{codex, peer::HistoryReader};
mod index;
use crate::ServerState;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::{BufReader, Read},
    path::{Path, PathBuf},
};
use synchord_protocol::{
    AgentKind, ContinueNativeSessionParams, ImportNativeSessionResponse, ListNativeSessionsParams,
    ListNativeSessionsResponse, NativeHistoryOffer, NativeHistorySourceOffer,
    NativeSessionIdentity, NativeSessionSummary, ReadNativeSessionResponse, SessionId,
    SessionTransport,
};

pub(super) const DELETION_UNAVAILABLE: &str = "Codex desktop history is read-only at its original store: agentd cannot verify exclusive ownership by the Windows desktop writer; deleting its rollout or databases while it runs is unverified";
const MAX_ROWS: usize = 20_000;
const MAX_ROLLOUT: u64 = 512 * 1024 * 1024;
const CURSOR: &str = "codex-desktop-v1:";

pub(super) fn is_desktop(id: &NativeSessionIdentity) -> bool {
    id.agent == AgentKind::Codex
        && id.transport == SessionTransport::Native
        && id.native_session_id.starts_with("desktop:")
}
pub(super) fn location(state: &ServerState) -> Result<PathBuf, String> {
    state
        .native_history_locations
        .lock()
        .expect("history locations poisoned")
        .iter()
        .find(|p| p.agent == AgentKind::Codex && p.source_id == "desktop")
        .map(|p| PathBuf::from(p.directory.as_str()))
        .ok_or_else(|| "The desktop host has not provided a Codex desktop history directory".into())
}
pub(super) fn offers(default: &NativeHistoryOffer) -> Vec<NativeHistorySourceOffer> {
    vec![
        NativeHistorySourceOffer {
            id: "cli".into(),
            name: "Codex CLI".into(),
            resume: default.resume,
            copy_to_continue: false,
            import_read_only: false,
            deletion: default.deletion.clone(),
            deletion_unavailable_reason: default.deletion_unavailable_reason.clone(),
            hidden_deletion: None,
        },
        NativeHistorySourceOffer {
            id: "desktop".into(),
            name: "Codex desktop".into(),
            resume: false,
            copy_to_continue: true,
            import_read_only: false,
            deletion: None,
            deletion_unavailable_reason: Some(DELETION_UNAVAILABLE.into()),
            hidden_deletion: None,
        },
    ]
}
fn raw_id(id: &NativeSessionIdentity) -> Result<&str, String> {
    let raw = id
        .native_session_id
        .strip_prefix("desktop:")
        .ok_or("Not Codex desktop history")?;
    if !is_desktop(id) || !uuid::Uuid::parse_str(raw).is_ok_and(|u| u.to_string() == raw) {
        return Err("Invalid Codex desktop history identity".into());
    }
    Ok(raw)
}
#[derive(Clone)]
struct Record {
    path: PathBuf,
    summary: NativeSessionSummary,
    meta: Value,
    modified: std::time::SystemTime,
}
fn first_line(path: &Path) -> Result<Value, String> {
    let mut buf = Vec::new();
    BufReader::new(fs::File::open(path).map_err(|e| e.to_string())?)
        .take(128 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    let end = buf
        .iter()
        .position(|b| *b == b'\n')
        .ok_or("Codex rollout metadata is missing or too large")?;
    serde_json::from_slice(&buf[..end]).map_err(|e| e.to_string())
}
fn first_prompt(path: &Path) -> Result<Option<String>, String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(512 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let payload = &value["payload"];
        let prompt = if payload["type"] == "user_message" {
            payload["message"].as_str().map(str::to_owned)
        } else if payload["type"] == "item_completed"
            && matches!(
                payload["item"]["type"].as_str(),
                Some("UserMessage" | "userMessage")
            )
        {
            payload["item"]["content"].as_array().map(|parts| {
                parts
                    .iter()
                    .filter_map(|p| p["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        } else {
            None
        };
        if let Some(prompt) = prompt.filter(|p| !p.trim().is_empty()) {
            return Ok(Some(prompt.trim().chars().take(256).collect()));
        }
    }
    Ok(None)
}
fn walk(path: &Path, depth: usize, out: &mut Vec<Record>) -> Result<(), String> {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !metadata.is_dir() {
        return Err("Codex desktop sessions must be a regular directory, not a link".into());
    }
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() && depth < 4 {
            walk(&entry.path(), depth + 1, out)?;
        }
        if !kind.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("rollout-") || !name.ends_with(".jsonl") {
            continue;
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > MAX_ROLLOUT {
            return Err("Codex desktop rollout must be a bounded regular file".into());
        }
        let line = first_line(&path)?;
        if line["type"] != "session_meta" {
            return Err("Codex rollout did not start with session_meta".into());
        }
        let meta = line["payload"].clone();
        let id = meta["id"]
            .as_str()
            .ok_or("Codex rollout omitted its identity")?;
        if !uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id)
            || !name.ends_with(&format!("-{id}.jsonl"))
        {
            return Err("Codex rollout filename and identity disagree".into());
        }
        let modified = metadata.modified().map_err(|e| e.to_string())?;
        let summary = NativeSessionSummary {
            archived: path
                .components()
                .any(|c| c.as_os_str() == "archived_sessions"),
            copy_to_continue_unavailable_reason: None,
            hidden_reason: None,
            identity: NativeSessionIdentity {
                agent: AgentKind::Codex,
                transport: SessionTransport::Native,
                native_session_id: format!("desktop:{id}"),
            },
            title: meta["title"]
                .as_str()
                .map(|s| s.chars().take(256).collect())
                .or(first_prompt(&path)?)
                .unwrap_or_else(|| id.into()),
            workspace_path: None,
            source_workspace_path: meta["cwd"].as_str().map(str::to_owned),
            updated_at: Some(chrono::DateTime::<chrono::Utc>::from(modified).to_rfc3339()),
            model: None,
            busy: false,
            imported_session_id: None,
            snippet: None,
            source_name: Some("Codex desktop".into()),
            source_id: Some("desktop".into()),
        };
        out.push(Record {
            path,
            summary,
            meta,
            modified,
        });
        if out.len() > MAX_ROWS {
            return Err("Codex desktop history exceeds its catalog limit".into());
        }
    }
    Ok(())
}
fn catalog(root: &Path) -> Result<Vec<Record>, String> {
    let mut records = Vec::new();
    walk(&root.join("sessions"), 0, &mut records)?;
    walk(&root.join("archived_sessions"), 0, &mut records)?;
    records.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
    let mut seen = HashSet::new();
    if records
        .iter()
        .any(|r| !seen.insert(r.summary.identity.native_session_id.clone()))
    {
        return Err("Codex desktop history contains duplicate rollout identities".into());
    }
    Ok(records)
}

fn catalog_with_index(root: &Path, cache: &Path) -> Result<(Vec<Record>, Vec<String>), String> {
    let mut records = catalog(root)?;
    let mut notes = Vec::new();
    match index::catalog(root,cache) {
        Ok(indexed)=>for record in indexed {
            if let Some(raw)=records.iter_mut().find(|r|r.meta["id"]==record.meta["id"]) {
                if !record.summary.title.is_empty() {raw.summary.title=record.summary.title;}
                raw.summary.archived|=record.summary.archived;
            }else{records.push(record)}
        },
        Err(error)=>notes.push(format!("Indexed desktop history could not be read; available rollouts are still listed: {error}")),
    }
    for at in 0..records.len() {
        if records[at].meta["indexOnly"] != true
            && let Some(id) = records[at].meta["id"].as_str()
            && let Err(reason) = lineage(&records, id)
        {
            records[at].summary.copy_to_continue_unavailable_reason = Some(reason);
        }
    }
    records.sort_by(|a, b| {
        b.modified.cmp(&a.modified).then(
            a.summary
                .identity
                .native_session_id
                .cmp(&b.summary.identity.native_session_id),
        )
    });
    Ok((records, notes))
}

fn relative_for_import(path: &Path, root: &Path) -> Result<PathBuf, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "Rollout escaped its source directory")?;
    if relative.starts_with("archived_sessions") {
        Ok(PathBuf::from("sessions/native-history-archive").join(
            path.file_name()
                .ok_or("Missing archived rollout filename")?,
        ))
    } else {
        Ok(relative.to_path_buf())
    }
}
#[derive(Deserialize, Serialize)]
struct Cursor {
    offset: usize,
    query: String,
    store: String,
}
pub(super) async fn list(
    state: &ServerState,
    params: ListNativeSessionsParams,
) -> Result<ListNativeSessionsResponse, String> {
    match params.source_id.as_deref() {
        None | Some("cli") => {
            if params
                .cursor
                .as_deref()
                .is_some_and(|c| c.starts_with(CURSOR))
            {
                return Err("Codex desktop cursor cannot be used for CLI history".into());
            }
            let mut result = codex::list(params.cursor, params.query).await?;
            if location(state).is_ok() {
                // The desktop app's own threads in this catalog keep saying so.
                for s in result.sessions.iter_mut().filter(|s| s.source_id.is_none()) {
                    s.source_id = Some("cli".into());
                    s.source_name = Some("Codex CLI".into());
                }
            }
            Ok(result)
        }
        Some("desktop") => {
            let root = location(state)?;
            let query = params.query.unwrap_or_default().trim().to_lowercase();
            super::validate_opaque(
                if query.is_empty() { "empty" } else { &query },
                "history query",
                4096,
            )?;
            let store = root.to_string_lossy().into_owned();
            let offset = match params.cursor {
                None => 0,
                Some(cursor) => {
                    let c: Cursor = cursor
                        .strip_prefix(CURSOR)
                        .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
                        .and_then(|b| serde_json::from_slice(&b).ok())
                        .ok_or("Invalid Codex desktop cursor")?;
                    if c.query != query || c.store != store || c.offset > MAX_ROWS {
                        return Err(
                            "Codex desktop cursor does not match this source/search; refresh"
                                .into(),
                        );
                    }
                    c.offset
                }
            };
            let cache = state.durable_store.lock().await.root().to_path_buf();
            let (mut rows, notes) =
                tokio::task::spawn_blocking(move || catalog_with_index(&root, &cache))
                    .await
                    .map_err(|e| e.to_string())??;
            rows.retain(|r| {
                r.meta.pointer("/source/subagent").is_none()
                    && (query.is_empty()
                        || [
                            r.summary.title.as_str(),
                            r.summary.identity.native_session_id.as_str(),
                            r.summary.source_workspace_path.as_deref().unwrap_or(""),
                        ]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query)))
            });
            let more = offset + 100 < rows.len();
            let sessions = rows
                .into_iter()
                .skip(offset)
                .take(100)
                .map(|r| r.summary)
                .collect();
            let next_cursor = if more {
                Some(format!(
                    "{CURSOR}{}",
                    URL_SAFE_NO_PAD.encode(
                        serde_json::to_vec(&Cursor {
                            offset: offset + 100,
                            query,
                            store
                        })
                        .map_err(|e| e.to_string())?
                    )
                ))
            } else {
                None
            };
            Ok(ListNativeSessionsResponse {
                notes,
                sessions,
                next_cursor,
            })
        }
        _ => Err("Unknown Codex native history source".into()),
    }
}
fn lineage(records: &[Record], id: &str) -> Result<Vec<Record>, String> {
    let mut result = Vec::new();
    let mut current = id.to_owned();
    let mut seen = HashSet::new();
    loop {
        if result.len() >= 32 || !seen.insert(current.clone()) {
            return Err("Codex desktop history has cyclic or excessive lineage".into());
        }
        let record = records
            .iter()
            .find(|r| r.meta["id"] == current)
            .ok_or("Codex desktop history is missing a predecessor rollout")?
            .clone();
        if record.meta["indexOnly"] == true {
            return Err(index::NO_CONTEXT.into());
        }
        let next = record
            .meta
            .pointer("/history_base/thread_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        result.push(record);
        match next {
            Some(id) => current = id,
            None => return Ok(result),
        }
    }
}
/// Publish a complete file atomically without replacing an existing identity.
fn copy_new(source: &Path, target: &Path) -> Result<(), String> {
    let before = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
    if !before.is_file() || before.len() > MAX_ROLLOUT {
        return Err("Codex rollout must be a bounded regular file".into());
    }
    let directory = target.parent().ok_or("Missing rollout destination")?;
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let tmp = directory.join(format!(".native-history-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            output
                .set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        let mut input = fs::File::open(source).map_err(|e| e.to_string())?;
        let copied = std::io::copy(&mut input.by_ref().take(MAX_ROLLOUT + 1), &mut output)
            .map_err(|e| e.to_string())?;
        let after = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
        if copied != before.len()
            || before.len() != after.len()
            || before.modified().ok() != after.modified().ok()
        {
            return Err("Codex desktop history changed during its snapshot; retry after the native turn finishes".into());
        }
        output.sync_all().map_err(|e| e.to_string())?;
        drop(output);
        fs::hard_link(&tmp, target).map_err(|e| {
            format!("Cannot publish history without replacing an existing rollout: {e}")
        })?;
        Ok(())
    })();
    let _ = fs::remove_file(tmp);
    result
}
fn codex_home() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("CODEX_HOME") {
        return Ok(PathBuf::from(p));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|p| PathBuf::from(p).join(".codex"))
        .ok_or_else(|| "Codex has no home directory".into())
}
async fn fork(
    reader: &HistoryReader,
    id: &str,
    workspace: &str,
    params: Option<&ContinueNativeSessionParams>,
) -> Result<(Value, Vec<synchord_protocol::SessionConfigOption>), String> {
    let catalog = codex::call(&reader.rpc, "model/list", json!({"includeHidden":false})).await?;
    let model = params
        .and_then(|p| p.model.as_deref())
        .or_else(|| crate::model_catalog::codex_default(&catalog))
        .ok_or("Codex has no model for the copied conversation")?;
    let effort = params
        .and_then(|p| p.reasoning_effort.as_deref())
        .or_else(|| {
            crate::model_catalog::codex_rows(&catalog)
                .into_iter()
                .find(|r| r["model"] == model)
                .and_then(|r| r["defaultReasoningEffort"].as_str())
        })
        .unwrap_or("medium");
    let options = crate::codex_session::desktop_history_copy_options(&catalog, model, effort)?;
    // Only the public provider selection is consumed. Never inspect or copy
    // auth/account state from another installation.
    let effective = codex::call(&reader.rpc, "config/read", json!({"includeLayers":false})).await?;
    let provider = effective
        .pointer("/config/model_provider")
        .and_then(Value::as_str)
        .unwrap_or("openai");
    let value=codex::call(&reader.rpc,"thread/fork",json!({"threadId":id,"cwd":workspace,"model":model,"modelProvider":provider,"config":{"model_reasoning_effort":effort},"approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":"read-only","excludeTurns":false})).await?;
    if value["thread"]["id"]
        .as_str()
        .is_none_or(|fork| fork == id || uuid::Uuid::parse_str(fork).is_err())
    {
        return Err("Codex did not create a new desktop-history identity".into());
    }
    Ok((value, options))
}
pub(super) async fn read(
    state: &ServerState,
    identity: &NativeSessionIdentity,
) -> Result<ReadNativeSessionResponse, String> {
    let id = raw_id(identity)?.to_owned();
    let source = location(state)?;
    let source_root = source.clone();
    let cache = state.durable_store.lock().await.root().to_path_buf();
    let source_cache = cache.clone();
    let (records, _) =
        tokio::task::spawn_blocking(move || catalog_with_index(&source, &source_cache))
            .await
            .map_err(|e| e.to_string())??;
    let source = records
        .iter()
        .find(|r| r.meta["id"] == id)
        .ok_or("Codex desktop history is no longer present")?
        .clone();
    if source.meta["indexOnly"] == true {
        let cache = state.durable_store.lock().await.root().to_path_buf();
        return tokio::task::spawn_blocking(move || {
            index::read(&source_root, &cache, source.summary)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    let chain = lineage(&records, &id)?;
    let root = state.durable_store.lock().await.root().to_path_buf();
    let home = root
        .join("native-history-stage")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&home).map_err(|e| e.to_string())?;
    for r in chain {
        copy_new(
            &r.path,
            &home
                .join(".codex")
                .join(relative_for_import(&r.path, &source_root)?),
        )?;
    }
    let reader = HistoryReader::launch_with_home(AgentKind::Codex, Some(&home)).await?;
    let result=async {
        let (value,_)=fork(&reader,&id,&home.to_string_lossy(),None).await?;
        let fork_identity=NativeSessionIdentity {native_session_id:value["thread"]["id"].as_str().ok_or("Missing fork identity")?.into(),..identity.clone()};
        let mut read=codex::read_with(&reader.rpc,&fork_identity).await?;
        read.session=source.summary;read.notes.push("Preview reconstructed from a private rollout-only snapshot; the desktop store was not opened by a writer. Copying later takes a fresh snapshot.".into());Ok(read)
    }.await;
    reader.close().await;
    let _ = fs::remove_dir_all(home);
    result
}
pub(super) async fn continue_history(
    state: &ServerState,
    params: ContinueNativeSessionParams,
) -> Result<ImportNativeSessionResponse, String> {
    let id = raw_id(&params.identity)?.to_owned();
    if params
        .permission_mode
        .as_deref()
        .is_some_and(|m| m != "read-only")
    {
        return Err("Codex desktop copies start in read-only permissions; change the new conversation's posture after opening it".into());
    }
    let workspace = params
        .workspace_path
        .as_ref()
        .filter(|p| Path::new(p.as_str()).is_dir())
        .ok_or("A Codex desktop copy requires a host-mapped, available workspacePath")?
        .clone();
    let _lifecycle = state.session_lifecycle.lock().await;
    if let Some(session) = state
        .durable_store
        .lock()
        .await
        .find_native_copy(&params.identity)
    {
        return Ok(ImportNativeSessionResponse {
            session,
            already_imported: true,
            copied_to_continue: true,
            source_newer: false,
        });
    }
    let source = location(state)?;
    let source_root = source.clone();
    let cache = state.durable_store.lock().await.root().to_path_buf();
    let source_cache = cache.clone();
    let (records, _) =
        tokio::task::spawn_blocking(move || catalog_with_index(&source, &source_cache))
            .await
            .map_err(|e| e.to_string())??;
    let mut summary = records
        .iter()
        .find(|r| r.meta["id"] == id)
        .ok_or("Codex desktop history is no longer present")?
        .summary
        .clone();
    if let Some(reason) = &summary.copy_to_continue_unavailable_reason {
        return Err(reason.clone());
    }
    let chain = lineage(&records, &id)?;
    let home = codex_home()?;
    let existing = catalog_with_index(&home, &cache)?.0;
    if chain
        .iter()
        .any(|r| existing.iter().any(|e| e.meta["id"] == r.meta["id"]))
    {
        return Err("A predecessor identity already exists in this Codex profile; copying cannot replace or archive that native conversation".into());
    }
    let mut published = Vec::new();
    for r in &chain {
        let destination = home.join(relative_for_import(&r.path, &source_root)?);
        if let Err(error) = copy_new(&r.path, &destination) {
            for p in published {
                let _ = fs::remove_file(p);
            }
            return Err(error);
        }
        published.push(destination);
    }
    let reader = match HistoryReader::launch(AgentKind::Codex).await {
        Ok(r) => r,
        Err(e) => {
            for p in published {
                let _ = fs::remove_file(p);
            }
            return Err(e);
        }
    };
    let mut fork_id = None;
    let result = async {
        let (value, options) = fork(&reader, &id, workspace.as_str(), Some(&params)).await?;
        let native_id = value["thread"]["id"]
            .as_str()
            .ok_or("Missing native copy identity")?
            .to_owned();
        fork_id = Some(native_id.clone());
        let fork_identity = NativeSessionIdentity {
            agent: AgentKind::Codex,
            transport: SessionTransport::Native,
            native_session_id: native_id.clone(),
        };
        let read = codex::read_with(&reader.rpc, &fork_identity).await?;
        if !read.history_complete && !read.truncated {
            return Err("Codex copy history could not be verified completely".into());
        }
        // Only the snapshots just published by this request are archived.
        // Native history_base still needs them; never delete their UUIDs.
        for r in &chain {
            codex::call(
                &reader.rpc,
                "thread/archive",
                json!({"threadId":r.meta["id"]}),
            )
            .await?;
        }
        summary.workspace_path = Some(workspace);
        summary.model = value["model"].as_str().map(str::to_owned);
        state
            .durable_store
            .lock()
            .await
            .import_codex_desktop_copy(
                summary,
                super::preview_events(read.events, read.truncated),
                SessionId::new(),
                native_id,
                options,
            )
            .map_err(|e| e.to_string())
    }
    .await;
    if result.is_err() {
        if let Some(id) = fork_id {
            let _ = codex::call(&reader.rpc, "thread/delete", json!({"threadId":id})).await;
        }
        for r in chain {
            let _ = codex::call(
                &reader.rpc,
                "thread/delete",
                json!({"threadId":r.meta["id"]}),
            )
            .await;
        }
    }
    reader.close().await;
    result
}
