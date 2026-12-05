//! Migrate only Windows spellings. Preserve session/native identity and all
//! sidecars; keep the exact original index before consolidating project aliases.
use super::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub(super) fn migrate(root: &Path, value: &mut Value, original: &[u8]) -> Result<bool, String> {
    let Some(projects) = value["projects"].as_array() else {
        return Ok(false);
    };
    let mut paths: HashMap<String, Vec<(usize, String, WorkspaceRootId)>> = HashMap::new();
    let mut raw_paths = HashSet::new();
    let mut ids = HashSet::new();
    for (index, project) in projects.iter().enumerate() {
        let (Some(raw), Some(id)) = (
            project["workspacePath"].as_str(),
            project["workspaceRoot"].as_str(),
        ) else {
            return Ok(false);
        };
        // Already-invalid identical rows remain ordinary validation errors.
        if !raw_paths.insert(raw) || !ids.insert(id) {
            return Ok(false);
        }
        let path = AgentPath::new(raw).map_err(|e| e.to_string())?;
        paths.entry(path.as_str().to_owned()).or_default().push((
            index,
            raw.to_owned(),
            WorkspaceRootId::parse(id).map_err(|e| e.to_string())?,
        ));
    }
    let mut aliases = HashMap::<String, String>::new();
    let mut keep = HashMap::<usize, Value>::new();
    let mut changed = false;
    for (normalized, group) in &paths {
        changed |= group.iter().any(|(_, raw, _)| raw != normalized);
        let primary = AgentPath::new(normalized).map_err(|e| e.to_string())?;
        let mut chosen = 0;
        let mut metadata: Option<String> = None;
        for (position, (_, _, id)) in group.iter().enumerate().filter(|_| group.len() > 1) {
            if let Some(details) =
                crate::project_details::windows_alias_metadata(root, id, &primary)?
            {
                if metadata.as_ref().is_some_and(|current| current != &details) {
                    return Err(format!(
                        "Windows path aliases for {normalized} have conflicting project settings; state and native conversations were left in place"
                    ));
                }
                if metadata.is_none() {
                    chosen = position;
                    metadata = Some(details);
                }
            }
        }
        let mut row = projects[group[chosen].0].clone();
        row["workspacePath"] = Value::String(normalized.clone());
        let latest = group
            .iter()
            .filter_map(|(index, _, _)| projects[*index]["lastOpenedAtUnixMs"].as_u64())
            .max()
            .unwrap_or(0);
        row["lastOpenedAtUnixMs"] = Value::from(latest);
        for (_, _, id) in group {
            if id != &group[chosen].2 {
                aliases.insert(id.as_str().to_owned(), group[chosen].2.as_str().to_owned());
            }
        }
        keep.insert(group[0].0, row);
    }
    if !aliases.is_empty() {
        let digest = ring::digest::digest(&ring::digest::SHA256, original)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        write_atomically(
            root,
            &format!("windows-path-index-before-{digest}.json"),
            original,
        )
        .map_err(|e| e.to_string())?;
        let receipt = serde_json::to_vec_pretty(
            &serde_json::json!({"schemaVersion":1,"projectAliases":aliases}),
        )
        .map_err(|e| e.to_string())?;
        write_atomically(
            root,
            &format!("windows-path-aliases-{digest}.json"),
            &receipt,
        )
        .map_err(|e| e.to_string())?;
        changed = true;
    }
    value["projects"] = Value::Array(
        (0..projects.len())
            .filter_map(|index| keep.remove(&index))
            .collect(),
    );
    if let Some(sessions) = value["sessions"].as_array_mut() {
        for session in sessions {
            for key in ["workspaceRoot", "projectId"] {
                if let Some(replacement) = session[key]
                    .as_str()
                    .and_then(|id| aliases.get(id))
                    .cloned()
                {
                    session[key] = Value::String(replacement);
                }
            }
            if let Some(raw) = session["workspacePath"].as_str() {
                let normalized = AgentPath::new(raw).map_err(|e| e.to_string())?;
                changed |= normalized.as_str() != raw;
                session["workspacePath"] = Value::String(normalized.as_str().to_owned());
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aliases() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        Vec<u8>,
        SessionId,
        WorkspaceRootId,
        WorkspaceRootId,
    ) {
        let root = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let path = AgentPath::new(workspace.path().to_string_lossy()).unwrap();
        let mut store = DurableStore::open(root.path().to_path_buf()).unwrap();
        let original = store.touch_project(&path).unwrap();
        let alias = WorkspaceRootId::new();
        let id = SessionId::new();
        store
            .record_session(
                id.clone(),
                original.clone(),
                path.clone(),
                &synchord_protocol::AgentImplementation {
                    id: AgentKind::Codex,
                    name: "Codex".into(),
                    version: "fixture".into(),
                    protocol_version: 1,
                },
                "original-native-id".into(),
                SessionTransport::Native,
            )
            .unwrap();
        let mut value = serde_json::to_value(&store.state).unwrap();
        value["projects"][0]["workspacePath"] = Value::String(path.as_str().replace('\\', "/"));
        let mut other = value["projects"][0].clone();
        other["workspaceRoot"] = Value::String(alias.as_str().into());
        other["workspacePath"] = Value::String(format!("\\\\?\\{}", path.as_str()));
        value["projects"].as_array_mut().unwrap().push(other);
        value["sessions"][0]["workspaceRoot"] = Value::String(alias.as_str().into());
        value["sessions"][0]["workspacePath"] = Value::String(format!("\\\\?\\{}", path.as_str()));
        drop(store);
        let bytes = serde_json::to_vec(&value).unwrap();
        std::fs::write(root.path().join(STATE_FILE_NAME), &bytes).unwrap();
        (root, workspace, bytes, id, original, alias)
    }

    #[test]
    fn old_alias_projects_merge_with_original_native_identity_and_exact_recovery_copy() {
        let (root, _workspace, original, id, project, _alias) = aliases();
        let store = DurableStore::open(root.path().to_path_buf()).unwrap();
        assert_eq!(store.state.projects.len(), 1);
        assert_eq!(store.state.projects[0].workspace_root, project);
        assert_eq!(store.state.sessions[0].session_id, id);
        assert_eq!(
            store.state.sessions[0].native_session_id,
            "original-native-id"
        );
        assert_eq!(store.state.sessions[0].workspace_root, project);
        assert!(store.recovery_warning.is_none());
        let backups: Vec<_> = std::fs::read_dir(root.path())
            .unwrap()
            .map(Result::unwrap)
            .filter(|f| {
                f.file_name()
                    .to_string_lossy()
                    .starts_with("windows-path-index-before-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read(backups[0].path()).unwrap(), original);
        drop(store);
        let again = DurableStore::open(root.path().to_path_buf()).unwrap();
        assert_eq!(again.state.projects.len(), 1);
        assert_eq!(again.state.sessions[0].session_id, id);
    }

    #[test]
    fn version_two_aliases_merge_without_moving_a_conversation_to_the_project_root() {
        let (root, workspace, original, id, project, _alias) = aliases();
        let child = workspace.path().join("child");
        let expected = AgentPath::new(child.to_string_lossy()).unwrap();
        let mut index: Value = serde_json::from_slice(&original).unwrap();
        index["schemaVersion"] = Value::from(2);
        index["sessions"][0]["workspacePath"] =
            Value::String(format!("\\\\?\\{}", expected.as_str()));
        let path = root.path().join(STATE_FILE_NAME);
        fs::write(&path, serde_json::to_vec(&index).unwrap()).unwrap();

        let store = DurableStore::open(root.path().to_path_buf()).unwrap();
        assert!(store.recovery_warning.is_none());
        assert_eq!(store.state.projects.len(), 1);
        let session = store.session(&id).unwrap();
        assert_eq!(session.workspace_root, project);
        assert_eq!(session.workspace_path, expected);
        let persisted: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(persisted["schemaVersion"], 2);
        assert_eq!(persisted["sessions"][0]["workspacePath"], expected.as_str());
    }

    #[test]
    fn conflicting_project_settings_refuse_without_quarantining_or_replacing_the_index() {
        let (root, workspace, original, _id, first, second) = aliases();
        let dir = root.path().join("project-details");
        std::fs::create_dir(&dir).unwrap();
        for (id, name) in [(&first, "First settings"), (&second, "Second settings")] {
            let key = ring::digest::digest(&ring::digest::SHA256, id.as_str().as_bytes())
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>();
            let path = AgentPath::new(workspace.path().to_string_lossy()).unwrap();
            std::fs::write(dir.join(format!("project-{key}.json")),serde_json::to_vec(&serde_json::json!({
                "schemaVersion":1,"workspaceRoot":id,"workspacePath":path,"name":name,"folders":[path]
            })).unwrap()).unwrap();
        }
        let error = DurableStore::open(root.path().to_path_buf())
            .unwrap_err()
            .to_string();
        assert!(error.contains("conflicting project settings"), "{error}");
        assert_eq!(
            std::fs::read(root.path().join(STATE_FILE_NAME)).unwrap(),
            original
        );
        assert!(!std::fs::read_dir(root.path()).unwrap().any(|f| {
            f.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("state.corrupt")
        }));
    }
}
