use std::path::Path;

use serde_json::Value;

use super::{LoadFailure, PROJECTLESS_DIRECTORY, StateFile};
use crate::path_guard::relative_folder;

pub(super) const BASE_SCHEMA_VERSION: u32 = 1;
const DIRECTORY_SCHEMA_VERSION: u32 = 2;

pub(super) fn supports(version: u32) -> bool {
    matches!(version, BASE_SCHEMA_VERSION | DIRECTORY_SCHEMA_VERSION)
}

/// A missing version is the original unversioned format. Check explicitly
/// versioned files before attempting any migration or recovery writes.
pub(super) fn has_supported_version(value: Option<&Value>) -> Result<bool, LoadFailure> {
    let Some(value) = value else { return Ok(false) };
    let version = value
        .as_u64()
        .ok_or_else(|| LoadFailure::Corrupt("schemaVersion is not an unsigned integer".into()))?;
    if !u32::try_from(version).is_ok_and(supports) {
        return Err(LoadFailure::UnsupportedSchema(version));
    }
    Ok(true)
}

/// Keep writing v1 until a working directory needs v2. Older services
/// require a project's exact path or assume an owned projectless directory
/// is unused when only one of its subfolders is referenced.
pub(super) fn upgrade(state: &mut StateFile, root: &Path) {
    if state.schema_version != BASE_SCHEMA_VERSION {
        return;
    }
    let owned = root.join(PROJECTLESS_DIRECTORY);
    if state.sessions.iter().any(|session| {
        if session.projectless {
            let workspace = Path::new(session.workspace_path.as_str());
            relative_folder(&owned, workspace)
                .is_some_and(|relative| relative.components().count() != 1)
        } else {
            state.projects.iter().any(|project| {
                project.workspace_root == session.workspace_root
                    && project.workspace_path != session.workspace_path
            })
        }
    }) {
        state.schema_version = DIRECTORY_SCHEMA_VERSION;
    }
}
