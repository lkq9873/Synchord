//! A byte-for-byte legacy checkpoint and its matching journal, published
//! before schema 2. These bundles live for as long as their session does.
use super::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest<'a> {
    format_version: u32,
    session_id: &'a SessionId,
    snapshot_schema_version: u32,
    snapshot_sha256: String,
    journal_sha256: Option<String>,
}

fn read_regular(path: &Path, maximum: u64) -> Result<Option<Vec<u8>>, SessionSnapshotError> {
    let metadata = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !metadata.file_type().is_file() || metadata.len() > maximum {
        return Err(SessionSnapshotError::Invalid(
            "legacy backup input must be a bounded regular file".into(),
        ));
    }
    Ok(Some(fs::read(path)?))
}

fn verify_bundle(
    dir: &Path,
    snapshot: &[u8],
    journal: Option<&[u8]>,
    manifest: &[u8],
) -> Result<(), SessionSnapshotError> {
    if !fs::symlink_metadata(dir)?.file_type().is_dir() {
        return Err(SessionSnapshotError::Invalid(
            "legacy backup bundle is not an ordinary directory".into(),
        ));
    }
    for (name, expected) in [
        ("snapshot.json", Some(snapshot)),
        ("journal.jsonl", journal),
        ("manifest.json", Some(manifest)),
    ] {
        let actual = read_regular(&dir.join(name), MAX_SNAPSHOT_BYTES)?;
        if actual.as_deref() != expected {
            return Err(SessionSnapshotError::Invalid(format!(
                "pre-migration backup {name} is missing or changed; preserving the legacy head"
            )));
        }
        if expected.is_some() {
            // A bundle may itself have been copied/restored since its first
            // publication. Flush verified bytes again before trusting it.
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(dir.join(name))?
                .sync_all()?;
        }
    }
    sync_directory(dir)?;
    Ok(())
}

pub(super) fn preserve(root: &Path, id: &SessionId) -> Result<(), SessionSnapshotError> {
    let Some(snapshot) = read_regular(&snapshot_path(root, id), MAX_SNAPSHOT_BYTES)? else {
        return Ok(());
    };
    let value: serde_json::Value = serde_json::from_slice(&snapshot)
        .map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?;
    let version = match value.get("schemaVersion") {
        None => 0,
        Some(v) => v
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| {
                SessionSnapshotError::Invalid(
                    "invalid schema version in legacy backup input".into(),
                )
            })?,
    };
    if version == SNAPSHOT_SCHEMA_VERSION {
        return Ok(());
    }
    if version > 1 {
        return Err(SessionSnapshotError::UnsupportedSchema(version));
    }
    if value.get("sessionId").and_then(serde_json::Value::as_str) != Some(id.as_str()) {
        return Err(SessionSnapshotError::Invalid(
            "legacy backup identity does not match its session".into(),
        ));
    }
    let journal = read_regular(
        &crate::event_journal::journal_path(&root.join(crate::event_journal::EVENTS_DIRECTORY), id),
        MAX_SNAPSHOT_BYTES,
    )?;
    let manifest = serde_json::to_vec_pretty(&Manifest {
        format_version: 1,
        session_id: id,
        snapshot_schema_version: version,
        snapshot_sha256: segments::checksum(&snapshot),
        journal_sha256: journal.as_deref().map(segments::checksum),
    })
    .map_err(|e| SessionSnapshotError::Invalid(e.to_string()))?;
    let parent = segments::create_directory(root, id)?;
    // The name includes both inputs, so restoring schema 1 and then recording
    // more work creates a new bundle rather than overwriting the first one.
    let destination = parent.join(format!(
        "pre-migration-schema-{version}-{}",
        segments::checksum(&manifest)
    ));
    if fs::symlink_metadata(&destination).is_ok() {
        verify_bundle(&destination, &snapshot, journal.as_deref(), &manifest)?;
        sync_directory(&parent)?;
        sync_directory(&root.join(SNAPSHOTS_DIRECTORY))?;
        return Ok(());
    }
    let temporary = parent.join(format!("pre-migration.next-{}", Uuid::new_v4()));
    fs::create_dir(&temporary)?;
    let result = (|| {
        secure_directory(&temporary)?;
        for (name, bytes) in [
            ("snapshot.json", Some(snapshot.as_slice())),
            ("journal.jsonl", journal.as_deref()),
            ("manifest.json", Some(manifest.as_slice())),
        ] {
            if let Some(bytes) = bytes {
                write_atomically(&temporary, temporary.join(name), bytes)?;
            }
        }
        sync_directory(&temporary)?;
        // A published bundle is nonempty. Rename cannot replace another
        // nonempty bundle; a concurrent/retried publication must verify it.
        match fs::rename(&temporary, &destination) {
            Ok(()) => {}
            Err(_) if fs::symlink_metadata(&destination).is_ok() => {
                verify_bundle(&destination, &snapshot, journal.as_deref(), &manifest)?;
            }
            Err(e) => return Err(e.into()),
        }
        sync_directory(&parent)?;
        sync_directory(&root.join(SNAPSHOTS_DIRECTORY))?;
        Ok(())
    })();
    // Only our UUID-named unpublished directory is ever cleaned up here.
    if temporary.exists() {
        let _ = fs::remove_dir_all(&temporary);
    }
    result
}
